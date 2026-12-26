struct Blob {
    float2 center, half_size;
    float radius, exponent, opacity;
    uint layer;
    float4 stroke;               // RGB and top alpha
    float bottom, key_y, key_sigma, key_alpha;
    float contact_y, contact_sigma, contact_alpha;
    uint background;
};
struct Coupling { uint a, b; float k; uint layer; };
cbuffer Scene : register(b0) {
    uint count, groups, links, raster_pass;
    uint layers;
    float focus_width;
    uint flat_slot;
    float flat_edge;
    Blob blobs[8];
    Coupling edges[7];
    float theme_time, theme_scale;
    float2 theme_pointer;
    uint expanded_mask, pointer_present, reduced_motion, transient;
    uint hovered_mask, pressed_mask, dragging_mask, retiring_mask;
    uint menu_open, navigating, editing, uniform_revision;
    float2 theme_size_px, theme_origin_px;
    float4 theme_motion[8], theme_velocity[8];
    float4 theme_taskbar_px[8];
    float4 theme_base;
    uint theme_light, theme_high_contrast, theme_reduce_transparency, theme_has_palette;
    // 第 i 位表示 blobs[i] 属于 Alert，同时覆盖收起的 peek 和展开提醒。
    uint alert_mask;
    // 侧边 Compact 读数保留 expanded_mask 的材质位，但使用胶囊轮廓。
    uint expanded_shape_mask;
    uint2 scene_padding;
};
Texture2DArray<float4> content : register(t0);
static const uint FOCUS_RING = 1, MENU = 2;

#ifdef ISLAND_THEME
Texture2D<float4> theme_previous : register(t1);
Texture2D<float4> theme_history : register(t2);
Texture2D<float4> theme_desktop : register(t3);
SamplerState theme_sampler : register(s0);

// 可选的九点二项式模糊；未绑定桌面时 D3D11 采样返回透明黑。
float4 desktop_blur(float2 position_dip, float radius_dip) {
    float2 uv = position_dip * theme_scale / theme_size_px;
    float2 step_uv = radius_dip * theme_scale / theme_size_px;
    float4 sum = 0;
    [unroll] for (int y = -1; y <= 1; ++y)
        [unroll] for (int x = -1; x <= 1; ++x)
            sum += theme_desktop.SampleLevel(theme_sampler, uv + float2(x,y)*step_uv, 0)
                * ((x == 0 ? 2 : 1) * (y == 0 ? 2 : 1));
    return sum / 16;
}
#endif

float4 vertex(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
// (implicit distance, analytic gradient in physical pixel coordinates).
float3 contour(float2 p, Blob b, float edge) {
    // 与 Contour::shape_at 一致，只收紧贴边一侧的圆角。
    if ((b.half_size.x < b.half_size.y ? p.x : p.y) * edge > 0) b.radius *= 1 - abs(edge);
    float2 q = abs(p) - (b.half_size - b.radius);
    float2 c = max(q, 0);
    float2 direction = sign(p);
    if (max(c.x,c.y) == 0) {
        // 平角的两个距离相等时优先取贴边法线，端点也不画亮线。
        bool side = edge != 0 && b.half_size.x < b.half_size.y;
        return (side ? q.x >= q.y : q.x > q.y)
            ? float3(q.x - b.radius, direction.x, 0)
            : float3(q.y - b.radius, 0, direction.y);
    }
    float n=b.exponent;
    // 按较长分量归一化，和 CPU 命中共用同一高次幂计算。
    float m = max(c.x,c.y);
    float arc = n==2 ? length(c) : m * pow(1 + pow(abs(min(c.x,c.y)/m),n),1/n);
    float2 normal = n==2 ? c/arc : n==1 ? sign(c) : pow(abs(c/arc),n-1);
    return float3(arc-b.radius, normal*direction);
}
float3 contour(float2 p, Blob b, float edge, uint slot) {
#ifdef ISLAND_SHAPE
    bool expanded = (expanded_shape_mask & (1u << slot)) != 0;
    uint first = expanded ? ISLAND_SHAPE : 0u;
    uint n = expanded ? ISLAND_EXPANDED_SHAPE : ISLAND_SHAPE;
    [branch] if (n != 0u) {
        // 与 Polygon::sdf 共用顶点和半开射线规则，按实际宽高计算最近边与外法线。
        float2 size = 2 * b.half_size;
        float2 a = (asfloat(island_vertices[first+n-1]) - 0.5) * size;
        bool inside = false;
        float nearest = 1e30;
        float2 normal = float2(0, 1);
        [loop] for (uint i = 0; i < n; ++i) {
            float2 v = (asfloat(island_vertices[first+i]) - 0.5) * size;
            float2 e = v-a, q = p-a;
            float det = e.x*q.y - e.y*q.x;
            if ((a.y > p.y) != (v.y > p.y) && det*e.y > 0) inside = !inside;
            float along = dot(q,e), len2 = dot(e,e);
            float2 delta = along <= 0 ? q : along >= len2 ? p-v : float2(-e.y,e.x)*(det/max(len2,1e-30));
            float d2 = dot(delta,delta);
            if (d2 < nearest) {
                nearest = d2;
                // 恰落在边上时，奇偶判定取射线右侧（水平边取下侧），用该侧法线避免零梯度。
                normal = d2 > 0 ? delta : e.y != 0
                    ? float2(abs(e.y), -e.x*sign(e.y)) : float2(0,1);
            }
            a = v;
        }
        float3 field = float3(sqrt(nearest), normalize(normal));
        return inside ? -field : field;
    } else
#endif
    {
        return contour(p,b,edge);
    }
}
float distance_px(float3 field) { return field.x / max(length(field.yz),1e-4); }
float coverage(float d) { return 1.0 - smoothstep(-0.5, 0.5, d); }
float gaussian_tail(float x) { return rcp(1.0 + exp(1.59576912 * x * (1.0 + 0.044715 * x * x))); }
float shadow(float3 d, float sigma) {
    float tail = gaussian_tail(2.0);
    return saturate((gaussian_tail(clamp(distance_px(d)/sigma,-2,2))-tail)/(1.0-2.0*tail));
}
float3 bridge(float3 a, float3 b, float k, float h) {
    float3 field = lerp(b,a,h);
    field.x -= k*h*(1-h);
    return field;
}

#ifdef ISLAND_MATERIAL
// 材质作用于液桥合并后的连通面，包含外侧出血区；输出为预乘 RGBA。
struct IslandSurface {
    float2 position, uv, size, normal;
    float distance_dip, mask, shadow;
    uint slot;
    float4 background, base;
};
float4 material(IslandSurface s);
#endif

float4 pixel(float4 position : SV_Position) : SV_Target {
    float3 distances[8], strokes[8];
    float opacities[8];
    float3 paper = theme_has_palette ? theme_base.rgb : 0;
    float4 result = 0;
    // 焦点环和菜单独立于簇轮廓。共用返回值，避免 composite 调用 pixel 时 FXC 误报 X4000。
    if (raster_pass == FOCUS_RING) {
        Blob ring = blobs[0];
        float d = distance_px(contour(position.xy - ring.center, ring, 0));
        float alpha = coverage(abs(d) - focus_width * 0.5) * ring.opacity * ring.stroke.a;
        result = float4(ring.stroke.rgb, 1) * alpha;
    } else if (raster_pass == MENU) {
        // Composite the menu (including its text) at group opacity.
        result = content.Load(int4(position.xy, 0, 0)) * blobs[0].opacity;
    } else [loop] for (uint group=0; group<groups; ++group) {
        float nearest=1e20, opacity=0, base=0, shade=0;
        float3 stroke=0, field=0;
        float4 decor=0;
        uint slot=0;
        float occupied=0;
        [loop] for (uint i=0; i<count; ++i) {
            Blob b = blobs[i];
            if (b.layer != group) continue;
            float2 p = position.xy - b.center;
            float edge = i == flat_slot ? flat_edge : 0;
            float3 d = contour(p,b,edge,i);
            distances[i] = d;
            float local_d = distance_px(d);
            float individual = coverage(local_d)*b.opacity;
            // 只在所属 Blob 内侧铺底，避让共用液桥的锚点和单物理像素描边。
            [branch] if (layers > groups) {
                if (b.background == 0) {
                    occupied = max(occupied, individual);
                } else {
                    float4 bg = content.Load(int4(position.xy, b.background, 0));
                    // 各画布已有动效透明度，多层叠加后仍不能超出底面的预乘上限。
                    float mask = coverage(local_d + 1) * min(1, b.opacity / max(bg.a, 1e-4));
                    decor = bg*mask + decor*(1-individual);
                }
            }
            base = individual + base*(1-individual);
            float key = shadow(contour(p-float2(0,b.key_y),b,edge,i),b.key_sigma)*b.key_alpha;
            float contact = shadow(contour(p-float2(0,b.contact_y),b,edge,i),b.contact_sigma)*b.contact_alpha;
            float s = (key + (1-key)*contact)*b.opacity;
            // 只衰减投影。紧贴槽边的实体和 1px 内描边仍保留原覆盖率。
            float4 bounds = theme_taskbar_px[i];
            [branch] if (bounds.z > bounds.x) {
                float2 margin = min(position.xy - bounds.xy, bounds.zw - position.xy);
                s *= smoothstep(0.5, max(1, b.key_sigma), min(margin.x, margin.y));
            }
            shade = s + shade*(1-s);
            float t = saturate(0.5 + p.y / max(2*b.half_size.y,1e-4));
            // 描边按相对底色的差值参与液桥插值，避免浅色底叠加后超过预乘上限。
            strokes[i] = (b.stroke.rgb - paper) * lerp(b.stroke.a,b.bottom,t) * b.opacity;
            // 贴合处不留亮线，侧边和朝向工作区的圆角仍保留内描边。
            strokes[i] *= 1 - saturate(edge * (b.half_size.x < b.half_size.y ? d.y : d.z));
            opacities[i] = b.opacity;
            if (d.x <= nearest) {
                slot = i;
                nearest = d.x;
                field = d;
                stroke = strokes[i];
                opacity = b.opacity;
            }
        }
        [loop] for (uint j=0; j<links; ++j) {
            Coupling e = edges[j];
            if (e.layer == group) {
                float3 a=distances[e.a], b=distances[e.b];
                float h = e.k <= 1e-4 ? step(a.x,b.x) : saturate(0.5+0.5*(b.x-a.x)/e.k);
                field = bridge(a,b,e.k,h);
                stroke = lerp(strokes[e.b],strokes[e.a],h);
                opacity = lerp(opacities[e.b],opacities[e.a],h);
                strokes[e.b]=stroke;
                opacities[e.b]=opacity;
                distances[e.b] = field;
            }
        }
        float d = distance_px(field);
        float cover = coverage(d);
        float fill = max(base,cover*opacity);
        float4 ink = content.Load(int4(position.xy,group,0));
        float rim = cover-coverage(d+1);
        // 内容已带自身动效的透明度，包括锚点被吸收时的淡出。
        float ink_a = ink.a*cover;
#ifdef ISLAND_MATERIAL
        Blob local = blobs[slot];
        IslandSurface s;
        s.position = position.xy / theme_scale;
        s.uv = 0.5 + (position.xy - local.center) / max(2 * local.half_size, 1e-4);
        s.size = 2 * local.half_size / theme_scale;
        s.normal = field.yz / max(length(field.yz), 1e-4);
        s.distance_dip = d / theme_scale;
        s.mask = fill;
        s.shadow = shade;
        s.slot = slot;
        s.background = decor*(1-occupied);
        s.base = theme_base;
        float4 surface = material(s);
        // 色板主题由材质独占背景合成，材质可完全透明；旧主题保留原叠放顺序。
        if (!theme_has_palette) surface = s.background + surface*(1-s.background.a);
        float4 layer = ink*cover + surface*(1-ink_a);
#else
        // 未提供材质或 GPU 加载失败时，装饰背景不能盖住与正文配对的实色底面。
        float3 surface = stroke*rim + (theme_has_palette ? paper*fill : decor.rgb*(1-occupied));
        float4 layer = float4(ink.rgb*cover + surface*(1-ink_a), ink_a + fill*(1-ink_a));
        layer.a += shade*(1-layer.a);
#endif
        result = layer + result*(1-layer.a);
    }
    return result;
}
