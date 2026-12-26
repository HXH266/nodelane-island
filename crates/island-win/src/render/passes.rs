use super::{Pipeline, created, surface::Pass};
use island_core::{theme::Theme, view::DecodedImage};
use windows::{
    Win32::{
        Foundation::E_INVALIDARG,
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
        },
    },
    core::Result,
};

// t0 内容、t1 上一 Pass、t2 历史帧、t3 桌面；作者纹理从 t4 起连续绑定。
const FIRST_TEXTURE: u32 = 4;
const MAX_TEXTURES: usize = (D3D11_COMMONSHADER_INPUT_RESOURCE_SLOT_COUNT - FIRST_TEXTURE) as usize;
static UNBOUND: [Option<ID3D11ShaderResourceView>; MAX_TEXTURES] = [const { None }; MAX_TEXTURES];

#[derive(Clone)]
pub(super) struct Program {
    shaders: Vec<ID3D11PixelShader>,
    textures: Vec<Option<ID3D11ShaderResourceView>>,
    sampler: ID3D11SamplerState,
    history: bool,
    pub overlays: bool,
}

// 只读资源可跨绘制表面共享；中间结果和历史帧随各自的交换链缓冲重建。
#[derive(Default)]
pub(super) struct Targets {
    scratch: [Option<Target>; 2],
    history: Option<Target>,
    pub history_pass: Option<Pass>,
}

struct Target {
    texture: ID3D11Texture2D,
    input: ID3D11ShaderResourceView,
    output: ID3D11RenderTargetView,
}

fn desc((width, height): (u32, u32)) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    }
}

pub(super) fn upload(
    device: &ID3D11Device,
    src: &DecodedImage,
) -> Result<ID3D11ShaderResourceView> {
    let pitch = src.width.checked_mul(4).ok_or(E_INVALIDARG)?;
    if pitch == 0
        || src.height == 0
        || (pitch as usize).checked_mul(src.height as usize) != Some(src.bgra.len())
    {
        return Err(E_INVALIDARG.into());
    }
    let mut desc = desc((src.width, src.height));
    desc.Usage = D3D11_USAGE_IMMUTABLE;
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: src.bgra.as_ptr().cast(),
        SysMemPitch: pitch,
        ..Default::default()
    };
    // SAFETY: 唯一子资源的预乘 BGRA 数据已按行距和行数校验，创建时同步复制。
    unsafe {
        let texture = created(|out| device.CreateTexture2D(&desc, Some(&data), Some(out)))?;
        created(|out| device.CreateShaderResourceView(&texture, None, Some(out)))
    }
}

impl Target {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let mut desc = desc(size);
        desc.BindFlags |= D3D11_BIND_RENDER_TARGET.0 as u32;
        // SAFETY: 两个视图引用同一设备上的单层 BGRA 纹理，绘制时读写分离。
        unsafe {
            let texture = created(|out| device.CreateTexture2D(&desc, None, Some(out)))?;
            let input = created(|out| device.CreateShaderResourceView(&texture, None, Some(out)))?;
            let output = created(|out| device.CreateRenderTargetView(&texture, None, Some(out)))?;
            Ok(Self {
                texture,
                input,
                output,
            })
        }
    }
}

impl Targets {
    pub fn history_texture(&self) -> Option<&ID3D11Texture2D> {
        self.history.as_ref().map(|t| &t.texture)
    }

    fn scratch(&self, index: usize) -> &Target {
        self.scratch[index % 2]
            .as_ref()
            .expect("已准备主题中间纹理")
    }
}

impl Program {
    pub fn new(device: &ID3D11Device, theme: &Theme) -> Result<Self> {
        if theme.textures.len() > MAX_TEXTURES {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: 在设备所属线程同步创建，主着色器和各 Pass 字节码均由主题快照持有。
        unsafe {
            let shaders = theme
                .shader
                .iter()
                .chain(theme.passes.iter())
                .map(|bytes| created(|out| device.CreatePixelShader(bytes, None, Some(out))))
                .collect::<Result<_>>()?;
            let textures = theme
                .textures
                .iter()
                .map(|src| upload(device, src).map(Some))
                .collect::<Result<_>>()?;
            let sampler = created(|out| {
                device.CreateSamplerState(
                    &D3D11_SAMPLER_DESC {
                        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                        MaxAnisotropy: 1,
                        ComparisonFunc: D3D11_COMPARISON_NEVER,
                        MaxLOD: f32::MAX,
                        ..Default::default()
                    },
                    Some(out),
                )
            })?;
            Ok(Self {
                shaders,
                textures,
                sampler,
                history: theme.history,
                overlays: theme.overlays,
            })
        }
    }

    pub fn prepare(
        &self,
        gpu: &Pipeline,
        targets: &mut Targets,
        size: (u32, u32),
        pass: Pass,
    ) -> Result<()> {
        // 最后一遍直接写后备缓冲；一遍后处理用一张中间纹理，更多时只需两张交替读写。
        for slot in targets.scratch.iter_mut().take(self.shaders.len() - 1) {
            if slot.is_none() {
                *slot = Some(Target::new(&gpu.device, size)?);
            }
        }
        if self.history && targets.history_pass != Some(pass) {
            if targets.history.is_none() {
                targets.history = Some(Target::new(&gpu.device, size)?);
            }
            let target = targets.history.as_ref().expect("已准备历史帧");
            // SAFETY: 表面初次使用、成员变化或切换菜单/焦点环后，先清空未绑定的历史纹理。
            unsafe { gpu.context.ClearRenderTargetView(&target.output, &[0.; 4]) };
            targets.history_pass = Some(pass);
        }
        Ok(())
    }

    pub fn draw(
        &self,
        context: &ID3D11DeviceContext,
        output: &ID3D11RenderTargetView,
        targets: &Targets,
    ) {
        // SAFETY: 整条链共用 t0、t3 和常量。先切换输出再绑定刚写完的 t1，复写前解绑。
        unsafe {
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            let history = targets.history.as_ref().map(|t| t.input.clone());
            context.PSSetShaderResources(1, Some(&[None, history]));
            if !self.textures.is_empty() {
                context.PSSetShaderResources(FIRST_TEXTURE, Some(&self.textures));
            }
            for (i, shader) in self.shaders.iter().enumerate() {
                let dest = if i + 1 == self.shaders.len() {
                    output
                } else {
                    &targets.scratch(i).output
                };
                // 任意一遍都可 discard，丢弃的像素必须透明。
                context.ClearRenderTargetView(dest, &[0.; 4]);
                context.OMSetRenderTargets(Some(&[Some(dest.clone())]), None);
                if i != 0 {
                    context.PSSetShaderResources(
                        1,
                        Some(&[Some(targets.scratch(i - 1).input.clone())]),
                    );
                }
                context.PSSetShader(shader, None);
                context.Draw(3, 0);
                if i != 0 {
                    context.PSSetShaderResources(1, Some(&[None]));
                }
            }
            context.PSSetShaderResources(2, Some(&[None]));
            if !self.textures.is_empty() {
                context.PSSetShaderResources(FIRST_TEXTURE, Some(&UNBOUND[..self.textures.len()]));
            }
            context.PSSetSamplers(0, Some(&[None]));
        }
    }
}
