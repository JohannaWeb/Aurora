use vello::wgpu;

const YUV420_TO_RGBA_WGSL: &str = r#"
struct Params {
    width: u32,
    height: u32,
    color_space: u32, // 0 = BT.601, 1 = BT.709, 2 = BT.2020
    full_range: u32,  // 0 = limited (video/TV), 1 = full (JPEG)
}

@group(0) @binding(0) var y_tex: texture_2d<f32>;
@group(0) @binding(1) var u_tex: texture_2d<f32>;
@group(0) @binding(2) var v_tex: texture_2d<f32>;
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(4) var<uniform> params: Params;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }

    let y_raw = textureLoad(y_tex, vec2<i32>(i32(gid.x), i32(gid.y)), 0).r;
    let uv_coord = vec2<i32>(i32(gid.x >> 1u), i32(gid.y >> 1u));
    let u_raw = textureLoad(u_tex, uv_coord, 0).r;
    let v_raw = textureLoad(v_tex, uv_coord, 0).r;

    var yv: f32;
    var cb: f32;
    var cr: f32;
    if (params.full_range != 0u) {
        yv = y_raw;
        cb = u_raw - 0.5;
        cr = v_raw - 0.5;
    } else {
        yv = clamp((y_raw - 16.0 / 255.0) * (255.0 / 219.0), 0.0, 1.0);
        cb = (u_raw - 128.0 / 255.0) * (255.0 / 224.0);
        cr = (v_raw - 128.0 / 255.0) * (255.0 / 224.0);
    }

    var kr: f32 = 0.299;
    var kb: f32 = 0.114;
    if (params.color_space == 1u) {
        kr = 0.2126;
        kb = 0.0722;
    } else if (params.color_space == 2u) {
        kr = 0.2627;
        kb = 0.0593;
    }
    let kg = 1.0 - kr - kb;

    let r = clamp(yv + 2.0 * (1.0 - kr) * cr, 0.0, 1.0);
    let g = clamp(yv - (2.0 * kb * (1.0 - kb) / kg) * cb - (2.0 * kr * (1.0 - kr) / kg) * cr, 0.0, 1.0);
    let b = clamp(yv + 2.0 * (1.0 - kb) * cb, 0.0, 1.0);

    textureStore(out_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(r, g, b, 1.0));
}
"#;

pub(super) struct GpuYuvPipeline {
    pub(super) bind_group_layout: wgpu::BindGroupLayout,
    pub(super) compute_pipeline: wgpu::ComputePipeline,
}

impl GpuYuvPipeline {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aurora-yuv420-to-rgba"),
            source: wgpu::ShaderSource::Wgsl(YUV420_TO_RGBA_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("aurora-yuv420-bgl"),
            entries: &[
                tex_r8_entry(0),
                tex_r8_entry(1),
                tex_r8_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("aurora-yuv420-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let compute_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("aurora-yuv420-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        Self {
            bind_group_layout,
            compute_pipeline,
        }
    }
}

fn tex_r8_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(super) struct GpuVideoSlot {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) y_tex: wgpu::Texture,
    pub(super) u_tex: wgpu::Texture,
    pub(super) v_tex: wgpu::Texture,
    pub(super) out_tex: wgpu::Texture,
    pub(super) params_buf: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) vello_image: peniko::ImageData,
}

impl GpuVideoSlot {
    pub(super) fn new(
        device: &wgpu::Device,
        pipeline: &GpuYuvPipeline,
        image_handle: peniko::ImageData,
        width: u32,
        height: u32,
    ) -> Self {
        let cw = width.div_ceil(2).max(1);
        let ch = height.div_ceil(2).max(1);

        let y_tex = create_r8_texture(device, "aurora-video-y", width, height);
        let u_tex = create_r8_texture(device, "aurora-video-u", cw, ch);
        let v_tex = create_r8_texture(device, "aurora-video-v", cw, ch);
        let out_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aurora-video-rgba"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aurora-video-params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let y_view = y_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let u_view = u_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let v_view = v_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("aurora-video-bg"),
            layout: &pipeline.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&y_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&u_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&v_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&out_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        Self {
            width,
            height,
            y_tex,
            u_tex,
            v_tex,
            out_tex,
            params_buf,
            bind_group,
            vello_image: image_handle,
        }
    }
}

fn create_r8_texture(device: &wgpu::Device, label: &str, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}
