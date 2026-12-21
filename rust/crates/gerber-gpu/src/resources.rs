use gerber_geom::LayerGeometry;
use wgpu::util::DeviceExt;

pub struct LayerBindGroupLayouts {
    pub flags_only: wgpu::BindGroupLayout,
    pub sdf: wgpu::BindGroupLayout,
    pub line2: wgpu::BindGroupLayout,
}

impl LayerBindGroupLayouts {
    pub fn new(device: &wgpu::Device) -> Self {
        let storage_ro = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };

        let flags_only = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gerber_flags_only_bgl"),
            entries: &[storage_ro(0)],
        });

        let sdf = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gerber_sdf_bgl"),
            entries: &[storage_ro(0), storage_ro(1)],
        });

        let line2 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gerber_line2_bgl"),
            entries: &[storage_ro(0), storage_ro(1), storage_ro(2)],
        });

        Self {
            flags_only,
            sdf,
            line2,
        }
    }
}

pub struct LayerGpuResources {
    pub vertex_buffer: Option<wgpu::Buffer>,
    pub index_buffer: Option<wgpu::Buffer>,
    pub num_indices: u32,

    pub flags_buffer: wgpu::Buffer,
    pub flags_count: usize,
    pub flags_bg: wgpu::BindGroup,

    pub sdf_prim_buffer: Option<wgpu::Buffer>,
    pub sdf_bg: Option<wgpu::BindGroup>,
    pub num_sdf_prims: u32,

    pub stencil_chord_buffer: Option<wgpu::Buffer>,
    pub num_stencil_chord_verts: u32,
    pub stencil_arc_buffer: Option<wgpu::Buffer>,
    pub num_stencil_arc_verts: u32,
    pub stencil_cover_buffer: Option<wgpu::Buffer>,
    pub num_stencil_cover_verts: u32,

    pub line_instance_buffer: Option<wgpu::Buffer>,
    pub line_vertex_buffer: Option<wgpu::Buffer>,
    pub line2_bg: Option<wgpu::BindGroup>,
    pub num_lines: u32,

    pub outline_arc_buffer: Option<wgpu::Buffer>,
    pub outline_arc_bg: Option<wgpu::BindGroup>,
    pub num_outline_arcs: u32,

    pub mask_vertex_buffer: Option<wgpu::Buffer>,
    pub mask_index_buffer: Option<wgpu::Buffer>,
    pub mask_num_indices: u32,

    pub geom_rev: u64,
    pub flags_rev: u64,
}

impl LayerGpuResources {
    pub fn from_geometry(
        device: &wgpu::Device,
        layouts: &LayerBindGroupLayouts,
        geom: &LayerGeometry,
        geom_rev: u64,
        flags_rev: u64,
    ) -> Self {
        let flags_u32: Vec<u32> = if geom.entity_flags.is_empty() {
            vec![0u32]
        } else {
            geom.entity_flags.iter().map(|&b| b as u32).collect()
        };
        let flags_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gerber_entity_flags"),
            contents: bytemuck::cast_slice(&flags_u32),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let flags_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gerber_flags_bg"),
            layout: &layouts.flags_only,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: flags_buffer.as_entire_binding(),
            }],
        });

        let (vertex_buffer, index_buffer, num_indices) =
            if !geom.fill_vertices.is_empty() && !geom.fill_indices.is_empty() {
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_fill_vb"),
                    contents: bytemuck::cast_slice(&geom.fill_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_fill_ib"),
                    contents: bytemuck::cast_slice(&geom.fill_indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (Some(vb), Some(ib), geom.fill_indices.len() as u32)
            } else {
                (None, None, 0)
            };

        let (sdf_prim_buffer, sdf_bg, num_sdf_prims) = if !geom.sdf_primitives.is_empty() {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gerber_sdf_prims"),
                contents: bytemuck::cast_slice(&geom.sdf_primitives),
                usage: wgpu::BufferUsages::STORAGE,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gerber_sdf_bg"),
                layout: &layouts.sdf,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: flags_buffer.as_entire_binding(),
                    },
                ],
            });
            (Some(buf), Some(bg), geom.sdf_primitives.len() as u32)
        } else {
            (None, None, 0)
        };

        let (stencil_chord_buffer, num_stencil_chord_verts) =
            if !geom.stencil_chord_verts.is_empty() {
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_stencil_chords"),
                    contents: bytemuck::cast_slice(&geom.stencil_chord_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (Some(buf), geom.stencil_chord_verts.len() as u32)
            } else {
                (None, 0)
            };

        let (stencil_arc_buffer, num_stencil_arc_verts) = if !geom.stencil_arc_verts.is_empty() {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gerber_stencil_arcs"),
                contents: bytemuck::cast_slice(&geom.stencil_arc_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            (Some(buf), geom.stencil_arc_verts.len() as u32)
        } else {
            (None, 0)
        };

        let (stencil_cover_buffer, num_stencil_cover_verts) =
            if !geom.stencil_cover_verts.is_empty() {
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_stencil_cover"),
                    contents: bytemuck::cast_slice(&geom.stencil_cover_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (Some(buf), geom.stencil_cover_verts.len() as u32)
            } else {
                (None, 0)
            };

        let (line_instance_buffer, line_vertex_buffer, line2_bg, num_lines) =
            if !geom.outline_lines.is_empty() && !geom.outline_vertices.is_empty() {
                let inst_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_line_instances"),
                    contents: bytemuck::cast_slice(&geom.outline_lines),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let vert_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_line_verts"),
                    contents: bytemuck::cast_slice(&geom.outline_vertices),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("gerber_line2_bg"),
                    layout: &layouts.line2,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: inst_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: vert_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: flags_buffer.as_entire_binding(),
                        },
                    ],
                });
                (
                    Some(inst_buf),
                    Some(vert_buf),
                    Some(bg),
                    geom.outline_lines.len() as u32,
                )
            } else {
                (None, None, None, 0)
            };

        let (outline_arc_buffer, outline_arc_bg, num_outline_arcs) =
            if !geom.outline_arcs.is_empty() {
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_outline_arcs"),
                    contents: bytemuck::cast_slice(&geom.outline_arcs),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("gerber_outline_arc_bg"),
                    layout: &layouts.sdf,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: flags_buffer.as_entire_binding(),
                        },
                    ],
                });
                (Some(buf), Some(bg), geom.outline_arcs.len() as u32)
            } else {
                (None, None, 0)
            };

        let (mask_vertex_buffer, mask_index_buffer, mask_num_indices) =
            if geom.got_mask && !geom.mask.is_empty() {
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_mask_vb"),
                    contents: bytemuck::cast_slice(&geom.mask.vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gerber_mask_ib"),
                    contents: bytemuck::cast_slice(&geom.mask.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (Some(vb), Some(ib), geom.mask.indices.len() as u32)
            } else {
                (None, None, 0)
            };

        Self {
            vertex_buffer,
            index_buffer,
            num_indices,
            flags_buffer,
            flags_count: flags_u32.len(),
            flags_bg,
            sdf_prim_buffer,
            sdf_bg,
            num_sdf_prims,
            stencil_chord_buffer,
            num_stencil_chord_verts,
            stencil_arc_buffer,
            num_stencil_arc_verts,
            stencil_cover_buffer,
            num_stencil_cover_verts,
            line_instance_buffer,
            line_vertex_buffer,
            line2_bg,
            num_lines,
            outline_arc_buffer,
            outline_arc_bg,
            num_outline_arcs,
            mask_vertex_buffer,
            mask_index_buffer,
            mask_num_indices,
            geom_rev,
            flags_rev,
        }
    }

    pub fn update_flags(&self, queue: &wgpu::Queue, flags: &[u8]) {
        if flags.is_empty() || flags.len() > self.flags_count {
            return;
        }
        let u32s: Vec<u32> = flags.iter().map(|&b| b as u32).collect();
        queue.write_buffer(&self.flags_buffer, 0, bytemuck::cast_slice(&u32s));
    }

    pub fn has_outline_mask(&self) -> bool {
        self.mask_vertex_buffer.is_some()
            && self.mask_index_buffer.is_some()
            && self.mask_num_indices > 0
    }
}
