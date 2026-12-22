fn pip_hand_drawn(hand: &mut HandDrawn<'_>) {
    struct PipGpu {
        format: wgpu::TextureFormat,
        lens_bgl: wgpu::BindGroupLayout,
        lens_pipeline: wgpu::RenderPipeline,
        reticle_bgl: wgpu::BindGroupLayout,
        reticle_pipeline: wgpu::RenderPipeline,
        sampler: wgpu::Sampler,
        reticle_sampler: wgpu::Sampler,
        uniform_buf: wgpu::Buffer,
        cached_view_ptr: usize,
        lens_bg: ::core::option::Option<wgpu::BindGroup>,
        cached_ret_id: u64,
        reticle_tex: ::core::option::Option<wgpu::Texture>,
        reticle_bg: ::core::option::Option<wgpu::BindGroup>,
        reticle_vb: ::core::option::Option<wgpu::Buffer>,
        reticle_vb_bytes: u64,
    }

    type CapturedView = (wgpu::Texture, wgpu::TextureView, wgpu::TextureFormat, [u32; 2]);

    ::tacz_horizon::client_render::pip_scope::with_hand_draw(
        hand.size,
        hand.view_proj.to_cols_array(),
        |payload, captured_slot, gpu_slot, reticle_scratch, logged_formats| {
            let Some(captured) = captured_slot
                .as_ref()
                .and_then(|b| b.downcast_ref::<CapturedView>())
            else {
                return;
            };
            let (scope_tex, scope_view, view_format, _view_size) = captured;

            if !*logged_formats {
                *logged_formats = true;
                ::std::eprintln!(
                    "[tacz-pip] active: view_format={:?}, hand_format={:?}, hand_size={:?}, view_size={:?}",
                    view_format,
                    hand.color_format,
                    hand.size,
                    _view_size
                );
            }

            let needs_init = gpu_slot
                .as_ref()
                .and_then(|b| b.downcast_ref::<PipGpu>())
                .is_none_or(|g| g.format != hand.color_format);

            if needs_init {
                let device = hand.device;
                let lens_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_lens_shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        ::tacz_horizon::client_render::pip_scope::SCOPE_LENS_WGSL.into(),
                    ),
                });
                let reticle_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_reticle_shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        ::tacz_horizon::client_render::pip_scope::SCOPE_RETICLE_WGSL.into(),
                    ),
                });
                let make_bgl = |label| {
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: ::core::option::Option::Some(label),
                        entries: &[
                            wgpu::BindGroupLayoutEntry {
                                binding: 0,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: ::core::option::Option::None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 1,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                                count: ::core::option::Option::None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 2,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                                ty: wgpu::BindingType::Buffer {
                                    ty: wgpu::BufferBindingType::Uniform,
                                    has_dynamic_offset: false,
                                    min_binding_size: ::core::option::Option::None,
                                },
                                count: ::core::option::Option::None,
                            },
                        ],
                    })
                };
                let lens_bgl = make_bgl("tacz_pip_lens_bgl");
                let reticle_bgl = make_bgl("tacz_pip_reticle_bgl");
                let lens_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_lens_layout"),
                    bind_group_layouts: &[::core::option::Option::Some(&lens_bgl)],
                    immediate_size: 0,
                });
                let reticle_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: ::core::option::Option::Some("tacz_pip_reticle_layout"),
                        bind_group_layouts: &[::core::option::Option::Some(&reticle_bgl)],
                        immediate_size: 0,
                    });
                let lens_pipeline =
                    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: ::core::option::Option::Some("tacz_pip_lens_pipeline"),
                        layout: ::core::option::Option::Some(&lens_layout),
                        vertex: wgpu::VertexState {
                            module: &lens_shader,
                            entry_point: ::core::option::Option::Some("vs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            buffers: &[],
                        },
                        fragment: ::core::option::Option::Some(wgpu::FragmentState {
                            module: &lens_shader,
                            entry_point: ::core::option::Option::Some("fs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            targets: &[::core::option::Option::Some(wgpu::ColorTargetState {
                                format: hand.color_format,
                                blend: ::core::option::Option::Some(wgpu::BlendState::ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: ::core::option::Option::None,
                        multisample: wgpu::MultisampleState::default(),
                        multiview_mask: ::core::option::Option::None,
                        cache: ::core::option::Option::None,
                    });
                let ret_attrs = [
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 8,
                        shader_location: 1,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 16,
                        shader_location: 2,
                    },
                ];
                let reticle_pipeline =
                    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: ::core::option::Option::Some("tacz_pip_reticle_pipeline"),
                        layout: ::core::option::Option::Some(&reticle_layout),
                        vertex: wgpu::VertexState {
                            module: &reticle_shader,
                            entry_point: ::core::option::Option::Some("vs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            buffers: &[::core::option::Option::Some(wgpu::VertexBufferLayout {
                                array_stride: 24,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &ret_attrs,
                            })],
                        },
                        fragment: ::core::option::Option::Some(wgpu::FragmentState {
                            module: &reticle_shader,
                            entry_point: ::core::option::Option::Some("fs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            targets: &[::core::option::Option::Some(wgpu::ColorTargetState {
                                format: hand.color_format,
                                blend: ::core::option::Option::Some(wgpu::BlendState::ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: ::core::option::Option::None,
                        multisample: wgpu::MultisampleState::default(),
                        multiview_mask: ::core::option::Option::None,
                        cache: ::core::option::Option::None,
                    });
                let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    ..wgpu::SamplerDescriptor::default()
                });
                let reticle_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_reticle_sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Nearest,
                    min_filter: wgpu::FilterMode::Nearest,
                    ..wgpu::SamplerDescriptor::default()
                });
                let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_uniforms"),
                    size: 80,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                *gpu_slot = ::core::option::Option::Some(::std::boxed::Box::new(PipGpu {
                    format: hand.color_format,
                    lens_bgl,
                    lens_pipeline,
                    reticle_bgl,
                    reticle_pipeline,
                    sampler,
                    reticle_sampler,
                    uniform_buf,
                    cached_view_ptr: 0,
                    lens_bg: ::core::option::Option::None,
                    cached_ret_id: 0,
                    reticle_tex: ::core::option::Option::None,
                    reticle_bg: ::core::option::Option::None,
                    reticle_vb: ::core::option::Option::None,
                    reticle_vb_bytes: 0,
                }));
            }

            let Some(gpu) = gpu_slot.as_mut().and_then(|b| b.downcast_mut::<PipGpu>()) else {
                return;
            };

            // Determine linear<->sRGB transfer mode if view and hand formats differ.
            let fmt_is_srgb = |f: wgpu::TextureFormat| {
                matches!(
                    f,
                    wgpu::TextureFormat::Rgba8UnormSrgb
                        | wgpu::TextureFormat::Bgra8UnormSrgb
                        | wgpu::TextureFormat::Bc1RgbaUnormSrgb
                        | wgpu::TextureFormat::Bc2RgbaUnormSrgb
                        | wgpu::TextureFormat::Bc3RgbaUnormSrgb
                        | wgpu::TextureFormat::Bc7RgbaUnormSrgb
                )
            };
            let view_is_srgb = fmt_is_srgb(*view_format);
            let hand_is_srgb = fmt_is_srgb(hand.color_format);
            let view_linear_hdr = matches!(
                view_format,
                wgpu::TextureFormat::Rgba16Float
                    | wgpu::TextureFormat::Rgba32Float
                    | wgpu::TextureFormat::Rg11b10Ufloat
            ) || (!view_is_srgb && hand_is_srgb);
            let tone_mode = if view_linear_hdr && !hand_is_srgb {
                1.0
            } else if view_is_srgb && !hand_is_srgb {
                2.0
            } else {
                0.0
            };

            let uniforms = payload.draw.params.pack_uniforms(
                payload.center_ndc,
                payload.radii_ndc,
                payload.draw.time_s,
                payload.draw.opening,
                tone_mode,
            );
            hand.queue.write_buffer(&gpu.uniform_buf, 0, &uniforms);

            // Rebuild the lens bind group only when Horizon hands us a new target texture.
            let tex_key = (scope_tex as *const wgpu::Texture) as usize;
            if gpu.lens_bg.is_none() || gpu.cached_view_ptr != tex_key {
                gpu.cached_view_ptr = tex_key;
                gpu.lens_bg = ::core::option::Option::Some(
                    hand.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: ::core::option::Option::Some("tacz_pip_lens_bg"),
                        layout: &gpu.lens_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(scope_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: gpu.uniform_buf.as_entire_binding(),
                            },
                        ],
                    }),
                );
            }

            // Prepare reticle texture & dynamic vertex buffer (only upload texture on attachment change).
            let mut reticle_vert_count: u32 = 0;
            if let ::core::option::Option::Some(ret) = &payload.draw.reticle {
                if ret.tex_w > 0 && ret.tex_h > 0 && !ret.quads.is_empty() {
                    if gpu.cached_ret_id != ret.tex_id || gpu.reticle_bg.is_none() {
                        let tex_format = if hand_is_srgb {
                            wgpu::TextureFormat::Rgba8UnormSrgb
                        } else {
                            wgpu::TextureFormat::Rgba8Unorm
                        };
                        let size = wgpu::Extent3d {
                            width: ret.tex_w,
                            height: ret.tex_h,
                            depth_or_array_layers: 1,
                        };
                        let tex = hand.device.create_texture(&wgpu::TextureDescriptor {
                            label: ::core::option::Option::Some("tacz_pip_reticle_tex"),
                            size,
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: tex_format,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                            texture_binding_view_dimension: ::core::option::Option::None,
                        });
                        hand.queue.write_texture(
                            tex.as_image_copy(),
                            &ret.tex_rgba,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: ::core::option::Option::Some(ret.tex_w * 4),
                                rows_per_image: ::core::option::Option::Some(ret.tex_h),
                            },
                            size,
                        );
                        let tv = tex.create_view(&wgpu::TextureViewDescriptor::default());
                        gpu.reticle_bg = ::core::option::Option::Some(
                            hand.device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: ::core::option::Option::Some("tacz_pip_reticle_bg"),
                                layout: &gpu.reticle_bgl,
                                entries: &[
                                    wgpu::BindGroupEntry {
                                        binding: 0,
                                        resource: wgpu::BindingResource::TextureView(&tv),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 1,
                                        resource: wgpu::BindingResource::Sampler(
                                            &gpu.reticle_sampler,
                                        ),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 2,
                                        resource: gpu.uniform_buf.as_entire_binding(),
                                    },
                                ],
                            }),
                        );
                        gpu.reticle_tex = ::core::option::Option::Some(tex);
                        gpu.cached_ret_id = ret.tex_id;
                    }

                    let vert_count = payload.write_reticle_vertices(hand.size, reticle_scratch);
                    if vert_count > 0 && !reticle_scratch.is_empty() {
                        let byte_len = reticle_scratch.len() as u64;
                        if gpu.reticle_vb.is_none() || gpu.reticle_vb_bytes < byte_len {
                            let alloc = byte_len.next_power_of_two().max(4096);
                            gpu.reticle_vb = ::core::option::Option::Some(
                                hand.device.create_buffer(&wgpu::BufferDescriptor {
                                    label: ::core::option::Option::Some("tacz_pip_reticle_vb"),
                                    size: alloc,
                                    usage: wgpu::BufferUsages::VERTEX
                                        | wgpu::BufferUsages::COPY_DST,
                                    mapped_at_creation: false,
                                }),
                            );
                            gpu.reticle_vb_bytes = alloc;
                        }
                        if let ::core::option::Option::Some(vb) = &gpu.reticle_vb {
                            hand.queue.write_buffer(vb, 0, reticle_scratch.as_slice());
                            reticle_vert_count = vert_count;
                        }
                    }
                }
            }

            let Some(lens_bg) = gpu.lens_bg.as_ref() else {
                return;
            };
            let color_attachments = [::core::option::Option::Some(wgpu::RenderPassColorAttachment {
                view: hand.color_view,
                resolve_target: ::core::option::Option::None,
                depth_slice: ::core::option::Option::None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })];
            let mut pass = hand.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: ::core::option::Option::Some("tacz_pip_scope_pass"),
                color_attachments: &color_attachments,
                depth_stencil_attachment: ::core::option::Option::None,
                timestamp_writes: ::core::option::Option::None,
                occlusion_query_set: ::core::option::Option::None,
                multiview_mask: ::core::option::Option::None,
            });
            pass.set_pipeline(&gpu.lens_pipeline);
            pass.set_bind_group(0, lens_bg, &[]);
            pass.draw(0..6, 0..1);
            if reticle_vert_count > 0
                && let (
                    ::core::option::Option::Some(ret_bg),
                    ::core::option::Option::Some(ret_vb),
                ) = (gpu.reticle_bg.as_ref(), gpu.reticle_vb.as_ref())
            {
                pass.set_pipeline(&gpu.reticle_pipeline);
                pass.set_bind_group(0, ret_bg, &[]);
                pass.set_vertex_buffer(0, ret_vb.slice(..(reticle_vert_count as u64 * 24)));
                pass.draw(0..reticle_vert_count, 0..1);
            }
        },
    );
}
