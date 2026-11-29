//! Black bars under FSR 3 frame generation: what is black near the top and the bottom of the
//! colour without the interface is told to FidelityFX as not being the scene.
//!
//! FidelityFX's frame interpolation tells the interface from the scene by comparing the colour
//! without the interface with what is presented, pixel by pixel
//! (`ffx_frameinterpolation_inpainting.h`, `computeInpainting`): where the two differ at all the
//! generated frame takes the presented pixel (`CalculateStaticContentFactor` is 1 against
//! black), where they are the same it keeps the interpolated one. The bars a cutscene has above
//! and below its picture are black in both, so they are interpolated as scene: its samples of the
//! frame before and after are turned down only outside the generation rectangle
//! (`SampleTextureBilinear`), which is the whole back buffer here, and a generated frame shows
//! in the bars what the motion vectors and the optical flow bring over from the picture. The
//! frame the title rendered shows black there, and the two alternate. Looked at in 19 pictures of
//! the first boat mission's opening with frame generation on (2026-11-28): the bars of 13 black,
//! of 6 with rows of the picture in them, up to 49 of 255 in a picture a third the size.
//! (AMD's own remedy, `generationRect` "in case only a part of the screen is used e.g. due to
//! movie bars", maps the depth and the motion vectors onto that rectangle
//! (`ffx_frameinterpolation.cpp`: the colour rectangle is the interpolation rectangle): the
//! title's are of the whole picture, so they would have to be cut to it first.)
//!
//! Here FidelityFX is given a copy of the colour without the interface in which every black
//! pixel of the rows near the top and the bottom that are black from end to end (at eight places
//! across them) is a little blue (8 of 255): that is not what is presented, so the generated
//! frame has what is presented there, the bars and whatever the interface draws on them. Nothing
//! else changes: the copy is read by frame generation alone.
//!
//! That alone did not do it for the title's own cutscenes (2026-11-29): of 45 pictures of them
//! with the copy in use, 5 still had rows of faint dashes in the bars, up to 20 of 255, and one,
//! at a cut from one shot to the next, a band of 108 of 255 a third of the picture wide. On
//! Series S the bars are not in the colour without the interface at all: they are drawn in the
//! interface's plane, opaque, over a scene that is rendered whole underneath, and the colour
//! without the interface is the scene's plane. FidelityFX takes the presented pixel wherever the
//! two differ, which is everywhere under the bars but where the hidden scene is black itself:
//! there the two are the same, and the generated frame has what is interpolated from the hidden
//! scene of the frame before and after (at a cut, half of the shot before).
//!
//! So, with the interface's plane at hand, the copy is told apart from what is presented wherever
//! that plane covers the scene by half or more and FidelityFX would not take the presented pixel
//! by itself (`told`: none of the three is a tenth apart from what is presented, in linear light):
//! there the copy has what is presented with its blue moved (8 of 255 up, or a fifth down). What
//! is presented is worked out as [`crate::compose`] does it, rounded as the back buffer rounds
//! it. Under an interface that covers the scene the generated frame is then the presented one,
//! pixel for pixel, whatever the scene underneath is; elsewhere nothing changes.
//!
//! `VICTORY_FSR_BARS=<percent of the height at each end>`: 20 unless set; 50 is the whole
//! picture; 0: no copy, as before (neither of the two).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, PCSTR, s};

const SOURCE: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors=2), visibility=SHADER_VISIBILITY_PIXEL), RootConstants(num32BitConstants=3, b0, visibility=SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
Texture2D<float4> scene : register(t0);
Texture2D<float4> over : register(t1);
SamplerState smooth_ : register(s0);
// `rows`: the rows at each end looked at for black bars; `covered`: the interface's plane is at
// t1; `levels`: the steps the back buffer rounds a colour to (255 for eight bits; 0: not rounded).
cbuffer Ends : register(b0) { uint rows; uint covered; float levels; };
[RootSignature(RS)]
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float linear1(float c) {
    return c <= 0.04045 ? c / 12.92 : pow(abs((c + 0.055) / 1.055), 2.4);
}
// Whether FidelityFX takes the presented `p` by itself where the colour without the interface
// is `s`: its `CalculateStaticContentFactor` is 1 where one of the three is a tenth apart in
// linear light (0.85 of the other here, for what the two shaders round differently).
bool told(float3 s, float3 p) {
    float3 a = float3(linear1(s.r), linear1(s.g), linear1(s.b));
    float3 b = float3(linear1(p.r), linear1(p.g), linear1(p.b));
    float3 hi = max(a, b), lo = min(a, b);
    return (hi.r > 0 && lo.r <= 0.85 * hi.r) || (hi.g > 0 && lo.g <= 0.85 * hi.g) || (hi.b > 0 && lo.b <= 0.85 * hi.b);
}
[RootSignature(RS)]
float4 ps(float4 at : SV_Position) : SV_Target {
    uint width, height;
    scene.GetDimensions(width, height);
    float4 s = scene.Load(int3(at.xy, 0));
    uint y = (uint)at.y;
    if (covered != 0) {
        // The interface over the scene, as `compose` puts it (premultiplied), rounded as the
        // back buffer rounds it.
        float4 o = over.SampleLevel(smooth_, at.xy / float2(width, height), 0);
        float cover = saturate(o.a);
        if (cover >= 0.5) {
            float3 p = saturate(o.rgb + s.rgb * (1 - cover));
            if (levels > 0) p = floor(p * levels + 0.5) / levels;
            if (!told(s.rgb, p)) {
                // The scene underneath is of the interface's own colour (black under a black
                // bar): told apart by its blue, so that the presented pixel is what is shown.
                s.rgb = p;
                s.b = p.b < 0.25 ? p.b + 8.0 / 255.0 : p.b * 0.8;
                return s;
            }
        }
    }
    if ((y < rows || y + rows >= height) && !any(s.rgb)) {
        // A bar's row is black from end to end: looked at in eight places across it, so that a
        // black spot of the scene itself (a night sky beside a lamp) is left to be interpolated.
        bool bar = true;
        for (uint k = 0; k < 8; k++) {
            bar = bar && !any(scene.Load(int3((2 * k + 1) * width / 16, y, 0)).rgb);
        }
        if (bar) s.b = 8.0 / 255.0;
    }
    return s;
}
"#;

/// The copies kept: a present reads its own when it runs, and presents are a few ahead of the
/// card at the most.
const SLOTS: usize = 4;
/// The state the copies are in between their draws, and as FidelityFX is told.
const READ: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0);

/// The rows at each end, in percent of the height (`VICTORY_FSR_BARS`; 0: off).
fn percent() -> u32 {
    static PERCENT: OnceLock<u32> = OnceLock::new();
    *PERCENT.get_or_init(|| {
        std::env::var("VICTORY_FSR_BARS").ok().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(20).min(50)
    })
}

struct Marker {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// What the copies were made for.
    size: [u32; 2],
    format: DXGI_FORMAT,
    /// Each copy with the heap of the views it is drawn from: the colour without the interface,
    /// then the interface's plane (or none).
    slots: Vec<(ID3D12Resource, ID3D12DescriptorHeap)>,
    next: usize,
    /// From one view of a heap to the next.
    step: usize,
}

// SAFETY: D3D12 objects are free-threaded; used under the lock.
unsafe impl Send for Marker {}

static MARKER: Mutex<Option<Marker>> = Mutex::new(None);
/// The pipeline or a copy could not be made: not tried again.
static FAILED: AtomicBool = AtomicBool::new(false);

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointer is ours.
    unsafe {
        D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), s!("bars"), None, None, entry, target, 0, 0, &mut code, None)?;
    }
    code.ok_or_else(windows::core::Error::empty)
}

fn make(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<Marker> {
    let (vs, ps) = (compile(s!("vs"), s!("vs_5_1"))?, compile(s!("ps"), s!("ps_5_1"))?);
    // SAFETY: the blobs' own bytes, alive through the calls; plain object creation.
    unsafe {
        let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
        let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE { pShaderBytecode: b.GetBufferPointer(), BytecodeLength: b.GetBufferSize() };
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: code(&vs),
            PS: code(&ps),
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ..Default::default() },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        desc.RTVFormats[0] = format;
        desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let pso: ID3D12PipelineState = device.CreateGraphicsPipelineState(&desc)?;
        let mut slots = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            let mut texture: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(size[0]),
                    Height: size[1],
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                },
                READ,
                None,
                &mut texture,
            )?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 2,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            slots.push((texture.ok_or_else(windows::core::Error::empty)?, views));
        }
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        Ok(Marker { root, pso, size, format, slots, next: 0, step })
    }
}

/// The steps a back buffer of `format` rounds a colour to, for the shader to round as it does;
/// 0: not rounded (a float format, or one not known here).
fn levels(format: DXGI_FORMAT) -> f32 {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => 255.0,
        DXGI_FORMAT_R10G10B10A2_UNORM => 1023.0,
        _ => 0.0,
    }
}

/// Into `list` (our present's, open): a copy of `source`, the colour without the interface,
/// which is in `state` as the list runs and stays in it, with what is black near the top and
/// the bottom marked, and what `overlay` covers told apart from what is presented. `overlay` is
/// the interface's plane where it is composed over `source` for the back buffer of format
/// `back`: the texture, its state as the list runs (it stays in it) and the format it is read
/// in. The copy and the state it is left in; `None` if this is turned off, the texture is
/// typeless, or the copy could not be made: then `source` itself is given to FidelityFX, as
/// before.
pub(super) fn marked(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    source: &ID3D12Resource,
    state: u32,
    overlay: Option<(&ID3D12Resource, u32, DXGI_FORMAT)>,
    back: DXGI_FORMAT,
) -> Option<(ID3D12Resource, u32)> {
    let percent = percent();
    if percent == 0 || FAILED.load(Relaxed) {
        return None;
    }
    let host = crate::host::host()?;
    // SAFETY: a live texture.
    let desc = unsafe { source.GetDesc() };
    // (A typeless plane's copy would be of another format than the context was made for.)
    let format = crate::compose::view(&desc).filter(|f| *f == desc.Format)?;
    let size = [desc.Width as u32, desc.Height];
    let mut guard = MARKER.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|m| m.size != size || m.format != format) {
        // (What was recorded with the old copies has run before they go.)
        crate::host::settle_now(crate::host::WHY_SYNC);
        *guard = None;
    }
    if guard.is_none() {
        match make(device, size, format) {
            Ok(m) => {
                tracing::info!(
                    ?size,
                    format = format.0,
                    percent,
                    interface_plane = overlay.is_some(),
                    "FSR 3 frame generation: what is black near the top and the bottom of the colour without the interface is marked, and what the interface's plane covers is told apart from what is presented, so that black bars stay as they are presented (VICTORY_FSR_BARS=0: not)"
                );
                *guard = Some(m);
            }
            Err(e) => {
                tracing::warn!(error = %e, "FSR 3 frame generation: the copy that marks black bars could not be made; they are interpolated, as before");
                FAILED.store(true, Relaxed);
                return None;
            }
        }
    }
    let m = guard.as_mut()?;
    let slot = m.next;
    m.next = (m.next + 1) % m.slots.len();
    let (target, views) = &m.slots[slot];
    let state = D3D12_RESOURCE_STATES(state as i32);
    let sampled = state.contains(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
    // (The interface's plane as it is, never the texture the copy is made of.)
    let overlay = overlay.filter(|(o, ..)| o.as_raw() != source.as_raw());
    let over_state = overlay.map(|(_, s, _)| D3D12_RESOURCE_STATES(s as i32));
    let over_sampled = over_state.is_none_or(|s| s.contains(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE));
    let rows = size[1] * percent / 100;
    let view = |format| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
    };
    // SAFETY: an open list; live textures in the states told; the views are made in a heap no
    // present in flight reads (the ring is longer than the presents ahead of the card).
    unsafe {
        let first = views.GetCPUDescriptorHandleForHeapStart();
        device.CreateShaderResourceView(Some(source), Some(&view(format)), first);
        // (Without a plane, a view of nothing: it is not read, `covered` is 0.)
        let second = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + m.step };
        match overlay {
            Some((over, _, over_format)) => device.CreateShaderResourceView(Some(over), Some(&view(over_format)), second),
            None => device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&view(DXGI_FORMAT_R8G8B8A8_UNORM)), second),
        }
        let mut before = vec![crate::host::transition(target, READ, D3D12_RESOURCE_STATE_RENDER_TARGET)];
        if !sampled {
            before.push(crate::host::transition(source, state, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE));
        }
        if let (Some((over, ..)), Some(over_state), false) = (overlay, over_state, over_sampled) {
            before.push(crate::host::transition(over, over_state, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE));
        }
        list.ResourceBarrier(&before);
        let rtv = host.rtv(Some(target), None);
        list.OMSetRenderTargets(1, Some(&rtv), false, None);
        list.SetDescriptorHeaps(&[Some(views.clone())]);
        list.SetGraphicsRootSignature(&m.root);
        list.SetPipelineState(&m.pso);
        list.SetGraphicsRootDescriptorTable(0, views.GetGPUDescriptorHandleForHeapStart());
        list.SetGraphicsRoot32BitConstant(1, rows, 0);
        list.SetGraphicsRoot32BitConstant(1, u32::from(overlay.is_some()), 1);
        list.SetGraphicsRoot32BitConstant(1, levels(back).to_bits(), 2);
        list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        list.RSSetViewports(&[D3D12_VIEWPORT { Width: size[0] as f32, Height: size[1] as f32, MaxDepth: 1.0, ..Default::default() }]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
        list.DrawInstanced(3, 1, 0, 0);
        let mut after = vec![crate::host::transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET, READ)];
        if !sampled {
            after.push(crate::host::transition(source, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, state));
        }
        if let (Some((over, ..)), Some(over_state), false) = (overlay, over_state, over_sampled) {
            after.push(crate::host::transition(over, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, over_state));
        }
        list.ResourceBarrier(&after);
    }
    Some((target.clone(), READ.0 as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marking shader compiles (the compiler alone, no device).
    #[test]
    fn the_shader_compiles() {
        compile(s!("vs"), s!("vs_5_1")).expect("the vertex shader");
        compile(s!("ps"), s!("ps_5_1")).expect("the pixel shader");
    }

    #[test]
    fn the_back_buffer_rounds_to_its_bits() {
        assert_eq!(levels(DXGI_FORMAT_R8G8B8A8_UNORM), 255.0);
        assert_eq!(levels(DXGI_FORMAT_R10G10B10A2_UNORM), 1023.0);
        assert_eq!(levels(DXGI_FORMAT_R16G16B16A16_FLOAT), 0.0);
    }
}
