--[[
==IslandPlugin==
@id vesper-tide
@name 暮汐
@version 1.0.0
@api 1
@min_host 0.4.13
@description 海青与暮紫相接的半透明主题。展开时一线暖光沿液桥掠过，收起时沿原路退回。
@icon QuietHours
@tags 系统 主题
@license GPL-3.0-only
@source https://github.com/Wy2926/nodelane-island
==/IslandPlugin==
==Settings==
[transparency]
type = "slider"
label = "底色透明度"
description = "数值越高，越能看见背后的窗口。浅色或文字密集的背景建议调低。"
default = 18
min = 0
max = 32
step = 1
unit = "%"
==/Settings==
]]

assert(island.theme and island.theme.update, "暮汐需要支持 island.theme.update 的宿主")
assert(island.theme.apply {
    uniforms = {{island.settings.transparency / 100, 0, 0, 0}},
    radius = 13, expanded_radius = 26, expanded_exponent = 2,
    layout = { attachment_gap = 4 },
    typography = {
        label = { font_weight = 600 }, title = { font_weight = 650 },
        subtitle = { font_weight = 500 }, caption = { font_weight = 600 },
    },
    -- 副标题和标注用实色分层，避免与明亮桌面再混合一次。
    colors = {
        ["#EBEBF5B8"] = "#E7F5FF", ["#EBEBF58A"] = "#DCE9F7",
        ["#0A84FF"] = "#94F8DF",
    },
    controls = {
        button = { radius = 10, pressed = "#080E2660", border = "#94F8DF" },
        segmented = { radius = 10, background = "#080E265C", fill = "#26736F" },
        menu = { background = "#101629", hover = "#244A54", pressed = "#41283D", border = "#94F8DF70" },
        focus = { color = "#FFCF9F" },
    },
    hover_scale = 1.045, press_scale = 0.94,
    springs = {
        morph_expand = { response = 0.40, damping = 0.87 },
        morph_anchor = { response = 0.30, damping = 1 },
        morph_collapse = { response = 0.24, damping = 1 },
        morph_merge = { response = 0.32, damping = 0.95 },
        micro = { response = 0.28, damping = 0.75 },
        press = { response = 0.11, damping = 1 },
        button_press = { response = 0.11, damping = 1 },
        content = { response = 0.22, damping = 1 },
        digit = { response = 0.22, damping = 1 },
    },
    transitions = {
        -- 240 ms 时轮廓已走完约 95% 的行程，整条轨道按原宽淡入，倒放时在碰到边缘前淡出。
        expanded_delay_ms = 240, expanded_scale = 1, collapse_speed = 1.4,
        expand_tail_start = 0.75, expand_tail = 32,
        activity_blur = 0, activity_exit_blur = 0, blur = 0,
    },
    material = [[
        float4 material(IslandSurface s) {
            // 阴影只留在轮廓外，内侧透明度完全由滑块决定。
            float shade = s.shadow * (1 - s.mask) * 0.8;
            if (s.mask == 0) return float4(0, 0, 0, shade);

            // 全簇共用一条斜轴。展开时逐渐移交给最上层展开体，避免在液桥处切换局部 UV。
            uint card = firstbithigh(expanded_mask | 1u);
            float time = reduced_motion ? 0 : theme_motion[card].w;
            float follow = smoothstep(0, 0.24, time);
            float2 center = lerp(blobs[0].center, blobs[card].center, follow);
            float2 halfSize = lerp(blobs[0].half_size, blobs[card].half_size, follow);
            float2 axis = float2(1, 0.42);
            float x = clamp(dot(s.position * theme_scale - center, axis)
                            / max(dot(halfSize, axis), 1), -1, 1);
            float3 ink = lerp(float3(0.018, 0.12, 0.15), float3(0.17, 0.06, 0.14), 0.5 + 0.5*x);
            ink -= float3(0.043, 0.03, 0) * (1 - x*x);

            // 只在融合轮廓内侧 4 DIP 计算反光，正文下方保持深色。
            [branch] if (s.distance_dip > -4) {
                float hover = saturate(theme_motion[0].y);
                float press = hover * saturate((1 - theme_motion[0].x) / 0.06);
                float facing = dot(s.normal, float2(-0.6, -0.8));
                float warm = saturate(0.5 + 0.42*x - 0.38*facing + 0.35*press);
                float3 light = lerp(float3(0.35, 0.96, 0.90), float3(1, 0.62, 0.46), warm);

                // 展开秒数随收起倒放，光带在两端完全移出；宽高变化只加亮内沿。
                float pos = 3 * saturate((time - 0.02) / 0.36) - 1.5;
                float crest = 1 - smoothstep(0, 0.5, abs(x - pos));
                float2 speed = abs(theme_velocity[card].zw);
                float swell = reduced_motion ? 0 : saturate((speed.x + speed.y) / 2000);
                float rim = saturate(0.5 + (s.distance_dip + 1) * theme_scale);
                float soft = saturate(1 + s.distance_dip * 0.25);
                float shine = rim * (0.2 + 0.34*facing*facing + 0.2*hover - 0.18*press)
                            + soft*soft * (0.12 + 0.16*hover + 0.2*swell + 0.42*crest);
                ink = lerp(ink, lerp(light, float3(1, 0.98, 0.9), crest), saturate(shine));
            }
            float alpha = s.mask * (1 - theme_uniforms[0].x);
            return float4(ink * alpha, alpha + shade);
        }
    ]],
})

island.on("settings", function(settings)
    assert(island.theme.update({{settings.transparency / 100, 0, 0, 0}}))
end)
