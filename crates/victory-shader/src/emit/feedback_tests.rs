//! End-to-end test for bindless usage feedback (`VICTORY_BINDLESS_FEEDBACK=1`):
//! every texture a shader takes from the view heap stores 1 into dword `index`
//! of the raw UAV at `feedback_slot()`, in a container `dxil.dll` accepts.

use super::host::{Dispatch, Host, Root, View};
use super::{HostShader, lower, validator};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, ir, resource, structure};

fn native(body: &[u32]) -> NativeProgram {
    // Table of two descriptors at s0: entry 0 (dwords 0..8) is a 2D texture SRV,
    // entry 1 (dwords 8..12) is a raw buffer UAV.
    let mut words = vec![
        0xBE82_0300, // s_mov_b32 s2, s0
        0xBE83_0380, // s_mov_b32 s3, 0
        0xF40C_0201, // s_load_dwordx8 s[8:15], s[2:3], 0
        0xFA00_0000,
        0xF408_0401, // s_load_dwordx4 s[16:19], s[2:3], 32
        0xFA00_0020,
    ];
    words.extend_from_slice(body);
    words.push(0xBF81_0000); // s_endpgm
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 32,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![
            UsedResource {
                kind: ResourceType::Srv,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 8,
                user_data: 0,
                slot: 0,
            },
            UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 8,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 0,
                slot: 0,
            },
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 2 << 1,
            threads: [1, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

fn translate(native: &NativeProgram) -> HostShader {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource");
    let io = io::raise(&p, native).expect("io");
    let lowered = lower::lower(&lower::Parts {
        native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("lower");
    let shader = HostShader {
        stage: HwStage::Cs,
        dxil: lowered.dxil,
        user_data: lowered.user_data,
        static_samplers: lowered
            .samplers
            .iter()
            .map(|&w| super::StaticSampler::from_words(w))
            .collect(),
        samplers: lowered.samplers,
        root_cbvs: lowered.root_cbvs,
        root_srvs: lowered.root_srvs,
        root_uavs: lowered.root_uavs,
        root_indexed_views: Vec::new(),
    };
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        v.validate(&mut shader.dxil.clone())
            .expect("DXIL validation failed");
    } else {
        eprintln!("no dxil.dll; validation skipped");
    }
    shader
}

fn run_views(shader: &HostShader, s0: u32, views: &[View]) -> Vec<(&'static str, Vec<Vec<u32>>)> {
    let mut out = Vec::new();
    let _one = super::valu_tests::ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let ud_len = shader.user_data_dwords() as usize;
    let mut ud = vec![0u32; ud_len];
    for u in &shader.user_data {
        if u.slot == 0 && u.dword == 0 {
            ud[u.index as usize] = s0;
        }
    }
    for (label, host) in [("gpu", Host::new(false)), ("warp", Host::new(true))] {
        let Ok(host) = host else { continue };
        let (root, pso) = host
            .compute_pipeline(shader)
            .unwrap_or_else(|e| panic!("{label}: compute_pipeline failed: {e}"));
        let words = host
            .dispatch(
                &root,
                &pso,
                &Dispatch {
                    roots: vec![(0, Root::Constants(ud.clone()))],
                    views,
                    samplers: &[],
                    groups: [1, 1, 1],
                },
            )
            .unwrap_or_else(|e| panic!("{label}: dispatch failed: {e}"));
        out.push((label, words));
    }
    out
}

/// With a feedback slot, a texture taken from the view heap stores 1 into dword `index`
/// of the raw buffer at that slot, in a container `dxil.dll` accepts; the program's own
/// work is unchanged.
#[test]
fn a_texture_taken_from_the_heap_is_noted_in_the_feedback_buffer() {
    let program = native(&[
        0xBE94_0380, // s_mov_b32 s20, 0
        0xBE95_03FF,
        0x00C0_0000, // s_mov_b32 s21, 0x00c00000 (levels up to 12)
        0xBE96_0380, // s_mov_b32 s22, 0 (point filtering)
        0xBE97_0380, // s_mov_b32 s23, 0
        0x7E02_02FF,
        0x3E80_0000, // v_mov_b32 v1, 0.25
        0x7E04_02FF,
        0x3F00_0000, // v_mov_b32 v2, 0.5
        0xF09C_0F08,
        0x00A2_0301, // image_sample_lz v[3:6], v[1:2], s[8:15], s[20:23] dmask:0xf 2D
        0xE070_0000,
        0x8004_0300, // buffer_store_dword v3, off, s[16:19], 0
    ]);
    // The feedback buffer at heap slot 2, for this thread's translation only.
    super::shader::FEEDBACK_TEST.with(|f| f.set(Some(2)));
    let shader = translate(&program);
    super::shader::FEEDBACK_TEST.with(|f| f.set(None));
    let plain = translate(&program);
    assert_ne!(shader.dxil, plain.dxil, "the feedback store is in the translation");
    let texels = [[3.0f32, 0.0, 0.0, 1.0], [5.0, 0.0, 0.0, 1.0]];
    for (label, uavs) in run_views(
        &shader,
        0,
        &[View::Texture(2, 1, &texels), View::RawUav(4), View::RawUav(4)],
    ) {
        assert_eq!(f32::from_bits(uavs[0][0]), 3.0, "{label}: the sample as without feedback");
        // Slot 0 (the texture) noted; slot 1 (a raw buffer, not a texture) not.
        assert_eq!(uavs[1], [1, 0, 0, 0], "{label}: the feedback buffer");
    }
}
