struct Blob {
    float2 center, half_size;
    float radius, exponent, opacity;
    uint layer;
    float4 stroke;               // RGB and top alpha
    float bottom, key_y, key_sigma, key_alpha;
    float contact_y, contact_sigma, contact_alpha;
    uint background;
    float4 fill;                 // Straight-alpha capsule backdrop color.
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
};
Texture2DArray<float4> content : register(t0);
static const uint FOCUS_RING = 1, MENU = 2;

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
    float arc = n==2 ? length(c) : pow(dot(pow(c,n),float2(1,1)),1/n);
    float2 normal = n==2 ? c/arc : pow(abs(c/arc),n-1);
    return float3(arc-b.radius, normal*direction);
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

float4 pixel(float4 position : SV_Position) : SV_Target {
    // These top-level visuals are outside the cluster silhouette mask.
    if (raster_pass == FOCUS_RING) {
        Blob ring = blobs[0];
        float d = distance_px(contour(position.xy - ring.center, ring, 0));
        float alpha = coverage(abs(d) - focus_width * 0.5) * ring.opacity * ring.stroke.a;
        return float4(ring.stroke.rgb, 1) * alpha;
    }
    if (raster_pass == MENU) {
        // Composite the menu (including its text) at group opacity.
        return content.Load(int4(position.xy, 0, 0)) * blobs[0].opacity;
    }
    float3 distances[8], strokes[8];
    float strokes_a[8];
    float opacities[8];
    float4 result = 0;
    [loop] for (uint group=0; group<groups; ++group) {
        float nearest=1e20, opacity=0, base=0, shade=0;
        float3 stroke=0, field=0;
        float stroke_a=0, decor_a=0;
        float3 decor=0;
        float occupied=0;
        float4 gfill=float4(0,0,0,1);
        [loop] for (uint i=0; i<count; ++i) {
            Blob b = blobs[i];
            if (b.layer != group) continue;
            gfill = b.fill;
            float2 p = position.xy - b.center;
            float edge = i == flat_slot ? flat_edge : 0;
            float3 d = contour(p,b,edge);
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
                    float bg_a = bg.a * mask;
                    decor = bg.rgb * mask + decor * (1 - bg_a);
                    decor_a = bg_a + decor_a * (1 - bg_a);
                }
            }
            base = individual + base*(1-individual);
            float key = shadow(contour(p-float2(0,b.key_y),b,edge),b.key_sigma)*b.key_alpha;
            float contact = shadow(contour(p-float2(0,b.contact_y),b,edge),b.contact_sigma)*b.contact_alpha;
            float s = (key + (1-key)*contact)*b.opacity;
            shade = s + shade*(1-s);
            float t = saturate(0.5 + p.y / max(2*b.half_size.y,1e-4));
            strokes[i] = b.stroke.rgb * lerp(b.stroke.a,b.bottom,t) * b.opacity;
            float sa = lerp(b.stroke.a,b.bottom,t) * b.opacity;
            // 贴合处不留亮线，侧边和朝向工作区的圆角仍保留内描边。
            float keep = 1 - saturate(edge * (b.half_size.x < b.half_size.y ? d.y : d.z));
            strokes[i] *= keep;
            strokes_a[i] = sa * keep;
            opacities[i] = b.opacity;
            if (d.x <= nearest) {
                nearest = d.x;
                field = d;
                stroke = strokes[i];
                stroke_a = strokes_a[i];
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
                stroke_a = lerp(strokes_a[e.b],strokes_a[e.a],h);
                opacity = lerp(opacities[e.b],opacities[e.a],h);
                strokes[e.b]=stroke;
                strokes_a[e.b]=stroke_a;
                opacities[e.b]=opacity;
                distances[e.b] = field;
            }
        }
        float d = distance_px(field);
        float cover = coverage(d);
        float fill = max(base,cover*opacity);
        float4 ink = content.Load(int4(position.xy,group,0));
        float rim = saturate(cover - coverage(d+1));
        // 内容已带自身动效的透明度，包括锚点被吸收时的淡出。
        float ink_a = ink.a * cover;
        float3 ink_rgb = ink.rgb * cover;
        // 半透明底色位于插件背景与内描边下方，未覆盖处透出桌面。
        float occ = 1 - occupied;
        float d_a = decor_a * occ;
        float3 d_rgb = decor * occ;
        float fill_a = fill * gfill.a;
        float3 fill_rgb = gfill.rgb * fill_a;
        float3 surface_rgb = d_rgb + fill_rgb * (1 - d_a);
        float surface_a = d_a + fill_a * (1 - d_a);
        float sa = stroke_a * rim;
        float3 body_rgb = stroke * rim + surface_rgb * (1 - sa);
        float body_a = sa + surface_a * (1 - sa);
        float4 layer = float4(ink_rgb + body_rgb * (1 - ink_a), ink_a + body_a * (1 - ink_a));
        layer.a += shade*(1-layer.a);
        result = layer + result*(1-layer.a);
    }
    return result;
}
