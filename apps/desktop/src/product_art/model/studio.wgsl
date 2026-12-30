// Neutral studio lighting for the embedded glTF metal/roughness maps.
struct Camera {
    world: mat4x4<f32>,
    clip: mat4x4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var albedo_tex: texture_2d<f32>;
@group(0) @binding(3) var orm_tex: texture_2d<f32>;
@group(0) @binding(4) var normal_tex: texture_2d<f32>;
@group(0) @binding(5) var emissive_tex: texture_2d<f32>;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
}

@vertex fn vertex_main(@location(0) p: vec3<f32>, @location(1) n: vec3<f32>,
                       @location(2) t: vec4<f32>, @location(3) uv: vec2<f32>) -> Varying {
    var v: Varying;
    let world = camera.world * vec4f(p, 1.);
    v.position = camera.clip * world;
    v.world = world.xyz;
    v.normal = (camera.world * vec4f(n, 0.)).xyz;
    v.tangent = vec4f((camera.world * vec4f(t.xyz, 0.)).xyz, t.w);
    v.uv = uv;
    return v;
}

// Integrate a few broad key, fill and rim lights around the reflected ray.
fn studio(r: vec3f, roughness: f32) -> vec3f {
    let sigma = 0.015 + roughness * roughness * 0.42;
    let key = exp((dot(r, normalize(vec3f(-0.55,0.85,0.48))) - 1.) / (sigma + 0.065));
    let rim = exp((dot(r, normalize(vec3f(0.95,0.45,-0.42))) - 1.) / (sigma + 0.034));
    let strip = exp(-pow(abs(r.x+0.83),2.) / (0.22*sigma)) * smoothstep(-0.8,0.35,r.y);
    let sky = mix(vec3f(0.14,0.13,0.18),vec3f(0.82,0.85,0.94),smoothstep(-0.4,0.8,r.y));
    return sky + (vec3f(4.3,4.2,4.1)*key + vec3f(3.3,3.7,5.)*rim + vec3f(1.5)*strip)
               / (1.+6.*sigma);
}

@fragment fn fragment_main(v: Varying) -> @location(0) vec4f {
    let albedo = textureSample(albedo_tex, linear_sampler, v.uv).rgb;
    let orm = textureSample(orm_tex, linear_sampler, v.uv).rgb;
    let mapped = textureSample(normal_tex, linear_sampler, v.uv).xyz * 2. - 1.;
    let emission = textureSample(emissive_tex, linear_sampler, v.uv).rgb;
    let roughness = max(0.09,orm.g);
    let metal = orm.b;
    let ao = mix(0.32,1.,orm.r);
    var n = normalize(v.normal);
    if (abs(v.tangent.w) > 0.5 && dot(v.tangent.xyz,v.tangent.xyz) > 0.01) {
        let t = normalize(v.tangent.xyz - n * dot(v.tangent.xyz,n));
        let b = cross(n,t) * v.tangent.w;
        n = normalize(t * mapped.x + b * mapped.y + n * mapped.z);
    }

    let eye = normalize(vec3f(0.,0.,5.) - v.world);
    let key = max(dot(n,normalize(vec3f(-0.52,0.87,0.72))), 0.);
    let fill = max(dot(n,normalize(vec3f(0.78,0.28,0.58))), 0.);
    let ambient = mix(vec3f(0.22,0.21,0.32),vec3f(0.64,0.65,0.72),n.y*0.5+0.5);
    let diffuse = albedo * (ambient + vec3f(0.91,0.89,0.86)*key + vec3f(0.38,0.39,0.45)*fill);
    let f0 = mix(vec3f(0.043),albedo,metal);
    let fresnel = f0 + (max(vec3f(1.-roughness), f0) - f0) * pow(1. - clamp(dot(n,eye),0.,1.), 5.);
    let highlights = studio(reflect(-eye,n),roughness) * fresnel;
    let color = ao * (diffuse * (1.-metal) + highlights) + emission;
    // Compress only high-luminance reflections; resolve MSAA in Slint's
    // premultiplied sRGB space to avoid white halos on transparent edges.
    let mapped_color = min(color,vec3f(0.53)) + 0.47 * (1.-exp(-max(color-0.53, vec3f(0.))/0.48));
    return vec4f(pow(mapped_color,vec3f(1./2.2)),1.);
}
