fn pip_world_view_drawn(view: &mut WorldViewDrawn<'_>) {
    if view.id != ::tacz_horizon::client_render::pip_scope::TACZ_SCOPE_VIEW_ID {
        return;
    }

    struct PipFxGpu {
        format: wgpu::TextureFormat,
        bgl: wgpu::BindGroupLayout,
        pipeline: wgpu::RenderPipeline,
        uniform_buf: wgpu::Buffer,
        vb: ::core::option::Option<wgpu::Buffer>,
        vb_bytes: u64,
    }

    let cam = [view.camera.x, view.camera.y, view.camera.z];
    ::tacz_horizon::client_render::pip_scope::with_world_fx_draw(
        cam,
        |vert_count, vert_bytes, fx_slot| {
            let needs_init = fx_slot
                .as_ref()
                .and_then(|b| b.downcast_ref::<PipFxGpu>())
                .is_none_or(|g| g.format != view.color_format);

            if needs_init {
                let device = view.device;
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_world_fx_shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        ::tacz_horizon::client_render::pip_scope::SCOPE_WORLD_FX_WGSL.into(),
                    ),
                });
                let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_world_fx_bgl"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Depth,
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: ::core::option::Option::None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::VERTEX,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: ::core::option::Option::None,
                            },
                            count: ::core::option::Option::None,
                        },
                    ],
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_world_fx_layout"),
                    bind_group_layouts: &[::core::option::Option::Some(&bgl)],
                    immediate_size: 0,
                });
                let attrs = [
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 12,
                        shader_location: 1,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 20,
                        shader_location: 2,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 36,
                        shader_location: 3,
                    },
                ];
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_world_fx_pipeline"),
                    layout: ::core::option::Option::Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: ::core::option::Option::Some("vs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[::core::option::Option::Some(wgpu::VertexBufferLayout {
                            array_stride: 48,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attrs,
                        })],
                    },
                    fragment: ::core::option::Option::Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: ::core::option::Option::Some("fs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[::core::option::Option::Some(wgpu::ColorTargetState {
                            format: view.color_format,
                            blend: ::core::option::Option::Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        cull_mode: ::core::option::Option::None,
                        ..wgpu::PrimitiveState::default()
                    },
                    depth_stencil: ::core::option::Option::None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: ::core::option::Option::None,
                    cache: ::core::option::Option::None,
                });
                let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: ::core::option::Option::Some("tacz_pip_world_fx_uniforms"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                *fx_slot = ::core::option::Option::Some(::std::boxed::Box::new(PipFxGpu {
                    format: view.color_format,
                    bgl,
                    pipeline,
                    uniform_buf,
                    vb: ::core::option::Option::None,
                    vb_bytes: 0,
                }));
            }

            let Some(gpu) = fx_slot.as_mut().and_then(|b| b.downcast_mut::<PipFxGpu>()) else {
                return;
            };

            let mat = view.view_proj.to_cols_array();
            let mut ubytes = [0u8; 64];
            for i in 0..16 {
                let b = mat[i].to_le_bytes();
                ubytes[i * 4..(i + 1) * 4].copy_from_slice(&b);
            }
            view.queue.write_buffer(&gpu.uniform_buf, 0, &ubytes);

            let byte_len = vert_bytes.len() as u64;
            if gpu.vb.is_none() || gpu.vb_bytes < byte_len {
                let alloc = byte_len.next_power_of_two().max(4096);
                gpu.vb = ::core::option::Option::Some(
                    view.device.create_buffer(&wgpu::BufferDescriptor {
                        label: ::core::option::Option::Some("tacz_pip_world_fx_vb"),
                        size: alloc,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                );
                gpu.vb_bytes = alloc;
            }
            let Some(vb) = gpu.vb.as_ref() else {
                return;
            };
            view.queue.write_buffer(vb, 0, vert_bytes);

            let bg = view.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: ::core::option::Option::Some("tacz_pip_world_fx_bg"),
                layout: &gpu.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view.depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: gpu.uniform_buf.as_entire_binding(),
                    },
                ],
            });
            let color_attachments = [::core::option::Option::Some(wgpu::RenderPassColorAttachment {
                view: view.color_view,
                resolve_target: ::core::option::Option::None,
                depth_slice: ::core::option::Option::None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })];
            let mut pass = view.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: ::core::option::Option::Some("tacz_pip_world_fx_pass"),
                color_attachments: &color_attachments,
                depth_stencil_attachment: ::core::option::Option::None,
                timestamp_writes: ::core::option::Option::None,
                occlusion_query_set: ::core::option::Option::None,
                multiview_mask: ::core::option::Option::None,
            });
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, vb.slice(..byte_len));
            pass.draw(0..vert_count, 0..1);
        },
    );

    let tex_view = view.color.create_view(&wgpu::TextureViewDescriptor::default());
    ::tacz_horizon::client_render::pip_scope::store_captured_view(::std::boxed::Box::new((
        view.color.clone(),
        tex_view,
        view.color_format,
        view.size,
    )));
}
