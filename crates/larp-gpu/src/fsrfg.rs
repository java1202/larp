//! AMD FSR frame generation: the second of [`crate::dlssfg`]'s two
//! generators, through AMD's runtime ([`crate::ffx`]), which runs the newest
//! version the card has (FSR 4's frame generation on the cards that have
//! it, else FSR 3.1's frame interpolation). It generates one frame to each
//! of the title's.
//!
//! By default it is driven by hand (`frame-interpolation-api.md`, "Dispatch
//! frame generation"): AMD's replacement swap chain is not made, and
//! [`crate::dlssfg`] shows and paces the pictures itself. `LARP_FSR_PROXY=1`
//! opts in to AMD's swap chain ([`Proxy`]; local port of
//! iceboerg00/larp-amd#18): FidelityFX then calls the generator at each
//! present and paces the title's and the generated picture itself.
//! By hand, the configuration
//! and the preparation name `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`
//! (the generation has no flags), which keeps the
//! context off the swap chain, as AMD's sample does where it has no
//! replacement swap chain (`fsrapirendermodule.cpp`).
//!
//! A frame of the title's is given to it by three calls, in the order FSR 4
//! requires (`frame-interpolation-ml.md`, "Call order"), all recorded at the
//! title's present on [`crate::dlssfg`]'s list, on the graphics queue
//! (no asynchronous work): the configuration; the preparation, with the
//! frame's depth, motion vectors, jitter and camera, as the title gives
//! them to its own FidelityFX upscaler; and the generation, with the
//! title's picture in and the frame before it out. The three name one
//! frame number, one more than the last frame's: any other step, or a
//! reset, starts the generation anew.
//!
//! The context is not thread-safe (`frame-interpolation-api.md`, "Thread
//! safety"): it is made, used and destroyed under [`crate::dlssfg`]'s lock
//! of its presenting side.
//!
//! DittoSR's frame generation is the same three calls on its runtime
//! ([`ffx::Library::Ditto`]), which makes a context of its own (no
//! swap chain) and answers its preparation and generation with its warp.
//! It takes FSR 3.1's preparation (`ffxDispatchDescFrameGenerationPrepare`),
//! not FSR 4's second one: the first's fields are the start of the second's,
//! so the same description is passed with the first's type, and the camera's
//! axes after them are not read.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, ID3D12CommandQueue, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::Interface;

use crate::ffx::{self, Header, OK, Resource};

/// `FfxApiCreateContextFramegenerationFlags`.
const ASYNC_WORKLOADS: u32 = 1 << 0;
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// AMD's DX12 frame generation swap chain (`ffx_api_framegeneration_dx12.h`):
/// its creation for a window, the wait for its presents, and the version of
/// the headers these are from (4.0.0).
const CREATE_SWAP_CHAIN_FOR_HWND: u64 = 0x0003_0006;
const SWAP_CHAIN_WAIT_FOR_PRESENTS: u64 = 0x0003_0007;
const CREATE_SWAP_CHAIN_VERSION: u64 = 0x0003_000B;
const SWAP_CHAIN_HEADERS_VERSION: u32 = 4 << 22;

/// `ffxCreateContextDescFrameGenerationSwapChainForHwndDX12`.
#[repr(C)]
struct SwapChainForHwnd {
    header: Header,
    output: *mut *mut c_void,
    hwnd: HWND,
    desc: *const DXGI_SWAP_CHAIN_DESC1,
    fullscreen_desc: *const c_void,
    factory: *mut c_void,
    queue: *mut c_void,
}

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_SCRGB: u32 = 2;

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
struct CreateDesc {
    header: Header,
    flags: u32,
    display: [u32; 2],
    max_render: [u32; 2],
    format: u32,
}

/// `ffxCreateContextDescFrameGenerationVersion`.
#[repr(C)]
struct CreateVersion {
    header: Header,
    version: u32,
}

/// `ffxConfigureDescFrameGeneration`.
#[repr(C)]
struct Configure {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_context: *mut c_void,
    generation_callback: *const c_void,
    generation_callback_context: *mut c_void,
    enabled: bool,
    allow_async: bool,
    hudless: Resource,
    flags: u32,
    only_generated: bool,
    rect: [i32; 4],
    frame: u64,
}

/// `ffxDispatchDescFrameGenerationPrepareV2`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    list: *mut c_void,
    render: [u32; 2],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    frame_ms: f32,
    reset: bool,
    near: f32,
    far: f32,
    fov: f32,
    meters: f32,
    depth: Resource,
    vectors: Resource,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// `ffxDispatchDescFrameGeneration`.
#[repr(C)]
struct Generate {
    header: Header,
    list: *mut c_void,
    picture: Resource,
    outputs: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    frame: u64,
}

/// `FfxApiEffectMemoryUsage` and `ffxQueryDescFrameGenerationGetGPUMemoryUsage`.
#[repr(C)]
#[derive(Default)]
struct MemoryUsage {
    total: u64,
    aliasable: u64,
}

#[repr(C)]
struct MemoryQuery {
    header: Header,
    usage: *mut MemoryUsage,
}

// The headers' layouts on x64.
const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(crate) fn flags(depth_inverted: bool, vectors_jittered: bool, vectors_at_output: bool, picture: DXGI_FORMAT) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (depth_inverted, DEPTH_INVERTED),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
        (hdr(picture), HIGH_DYNAMIC_RANGE),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// The swap chain's colour space is left at DXGI's default, which for a
/// half-float picture is linear scRGB: the one picture format of ours that
/// is high dynamic range.
fn hdr(picture: DXGI_FORMAT) -> bool {
    picture == DXGI_FORMAT_R16G16B16A16_FLOAT
}

/// A frame generation context of the runtime's.
pub(crate) struct Context {
    /// The runtime that made it.
    library: ffx::Library,
    handle: ffx::Context,
    /// The number of the next frame given to it.
    next: AtomicU64,
    /// The version the runtime runs for it, as it names it.
    pub(crate) provider: String,
    /// The card memory it took, in bytes (0: not said).
    pub(crate) memory: u64,
}

// SAFETY: the runtime's handle, used under [`crate::dlssfg`]'s lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        let Some(api) = ffx::api(self.library) else { return };
        // Every list of ours that named the context has run (as for NGX's
        // feature, `crate::dlssfg`). The SDK's shutdown configures the
        // context off first to flush its replacement swap chain's work,
        // which there is none of here.
        // SAFETY: a context the runtime made.
        let result = unsafe { (api.destroy)(&mut self.handle, std::ptr::null()) };
        if result != OK {
            tracing::warn!(result, generator = self.library.name(), "frame generation: the context could not be destroyed");
        }
    }
}

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: *mut c_void,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    pub output: &'a ID3D12Resource,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub render: [u32; 2],
    /// As the title gives them to its upscaler: jitter in render pixels,
    /// the motion vectors' scale to pixels, the two plane distances in its
    /// order and the vertical field of view in radians.
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    /// The camera in the world: its position and its unit axes.
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
    /// The colour without the interface (`crate::hudless`), read by the
    /// configuration; none: the input stays empty.
    pub hudless: Option<&'a ID3D12Resource>,
}

impl Context {
    /// The runtime that made it.
    pub(crate) fn library(&self) -> ffx::Library {
        self.library
    }

    /// A context for pictures of `size` and `format`, from inputs of
    /// `render` at most, with creation `flags` ([`flags`]).
    pub(crate) fn make(
        library: ffx::Library,
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
    ) -> Result<Context, String> {
        let api = ffx::api(library).ok_or("no FidelityFX runtime")?;
        let mut backend = ffx::backend().ok_or("no host device")?;
        let mut version =
            CreateVersion { header: Header { kind: ffx::CREATE_FRAMEGENERATION_VERSION, next: &mut backend.header }, version: HEADERS_VERSION };
        let mut desc = CreateDesc {
            header: Header { kind: ffx::CREATE_FRAMEGENERATION, next: &mut version.header },
            flags,
            display: size,
            max_render: render,
            format: ffx::surface_format(format),
        };
        let mut handle: ffx::Context = std::ptr::null_mut();
        // SAFETY: a chain of descriptions that live until the call returns;
        // no allocation callbacks.
        let result = unsafe { (api.create)(&mut handle, &mut desc.header, std::ptr::null()) };
        if result != OK || handle.is_null() {
            return Err(format!("the context could not be made (FidelityFX {result})"));
        }
        // (DittoSR's own context answers no version query.)
        let provider = ffx::provider(library, &mut handle).unwrap_or_else(|| match library {
            ffx::Library::Amd => "?".to_owned(),
            ffx::Library::Ditto => "DittoSR".to_owned(),
        });
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery { header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE), usage: &mut usage };
        // SAFETY: a context the runtime made; it writes the usage.
        let memory = if unsafe { (api.query)(&mut handle, &mut query.header) } == OK { usage.total } else { 0 };
        Ok(Context { library, handle, next: AtomicU64::new(0), provider, memory })
    }

    /// Configures the context for `f` and records its preparation on `list`;
    /// the frame's number. `swap_chain`: AMD's swap chain calls the
    /// generation itself at the present (`Some(asynchronous)`), else the
    /// caller records it by hand.
    fn prepare(&self, list: &ID3D12GraphicsCommandList, f: &Frame, swap_chain: Option<bool>) -> Result<u64, String> {
        let api = ffx::api(self.library).ok_or("no FidelityFX runtime")?;
        let frame = self.next.fetch_add(1, Relaxed);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        let by_hand = swap_chain.is_none();
        let call_flags = if by_hand { NO_SWAP_CHAIN } else { 0 };
        let configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: f.swap_chain,
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: if by_hand { std::ptr::null() } else { proxy_generate as *const c_void },
            generation_callback_context: if by_hand { std::ptr::null_mut() } else { self.handle },
            enabled: true,
            allow_async: swap_chain == Some(true),
            hudless: f.hudless.map_or(Resource::NONE, |t| ffx::resource(t, ffx::STATE_COMPUTE_READ)),
            flags: call_flags,
            only_generated: false,
            rect,
            frame,
        };
        // SAFETY: a context the runtime made and a description that lives
        // until the call returns.
        let result = unsafe { (api.configure)(&mut handle, &configure.header) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        let prepare = Prepare {
            header: Header::new(match self.library {
                ffx::Library::Amd => ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2,
                // The first preparation's fields: the start of this one
                // (module comment).
                ffx::Library::Ditto => ffx::DISPATCH_FRAMEGENERATION_PREPARE,
            }),
            frame,
            flags: call_flags,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: f.frame_ms,
            reset: f.reset,
            near: f.planes[0],
            far: f.planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: ffx::resource(f.depth, ffx::STATE_COMPUTE_READ),
            vectors: ffx::resource(f.vectors, ffx::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        // SAFETY: as above; an open list of ours and live textures.
        let result = unsafe { (api.dispatch)(&mut handle, &prepare.header) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        Ok(frame)
    }

    /// Records the generation of the frame before `f`'s picture on `list`;
    /// Err: the call that failed and its code.
    pub(crate) fn generate(&self, list: &ID3D12GraphicsCommandList, f: &Frame) -> Result<(), String> {
        let frame = self.prepare(list, f, None)?;
        let api = ffx::api(self.library).ok_or("no FidelityFX runtime")?;
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        let mut outputs = [Resource::NONE; 4];
        outputs[0] = ffx::resource(f.output, ffx::STATE_UNORDERED_ACCESS);
        let hdr = hdr(f.format);
        let generate = Generate {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
            list: list.as_raw(),
            picture: ffx::resource(f.picture, ffx::STATE_COMPUTE_READ),
            outputs,
            count: 1,
            reset: f.reset,
            // scRGB's 1.0 is 80 nits: a range of 0 to 80 leaves its values
            // as they are in the runtime's linear colour.
            transfer: if hdr { TRANSFER_SCRGB } else { TRANSFER_SRGB },
            luminance: if hdr { [0.0, 80.0] } else { [0.0, 0.0] },
            rect,
            frame,
        };
        // SAFETY: as above.
        let result = unsafe { (api.dispatch)(&mut handle, &generate.header) };
        if result != OK {
            return Err(format!("the generation returned FidelityFX {result}"));
        }
        Ok(())
    }
}

/// Called by AMD's swap chain inside its present, with the generation's
/// description filled in (the back buffer in, its own texture out, the swap
/// chain's transfer function): passed on to the generator context that the
/// configuration named. The context outlives the calls: [`Proxy::disable`]
/// waits for the swap chain's presents before it goes.
unsafe extern "C" fn proxy_generate(desc: *mut Header, user: *mut c_void) -> u32 {
    let mut handle = user;
    let Some(api) = ffx::api(ffx::Library::Amd) else { return ffx::ERROR };
    // An HDR10 back buffer is described as generation by hand describes
    // it: its values as they are (no PQ curve, no luminance range). The
    // swap chain's own description (PQ over the monitor's range) left
    // blocks of wrong colour in the bright parts of the picture here.
    let mut described = (0, [0.0; 2]);
    // SAFETY: the runtime's own description, alive for this call, and a
    // context it made.
    let result = unsafe {
        if !desc.is_null() && (*desc).kind == ffx::DISPATCH_FRAMEGENERATION {
            let generate = desc.cast::<Generate>();
            described = ((*generate).transfer, (*generate).luminance);
            if !proxy_hdr() {
                (*generate).transfer = TRANSFER_SRGB;
                (*generate).luminance = [0.0, 0.0];
            }
        }
        (api.dispatch)(&mut handle, desc)
    };
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| {
        tracing::info!(
            result,
            swap_chain_transfer = described.0,
            swap_chain_luminance = ?described.1,
            as_the_swap_chain_describes = proxy_hdr(),
            "FSR proxy: the first generation called by AMD's swap chain"
        )
    });
    result
}

/// `LARP_FSR_PROXY=1`: AMD's swap chain is asked for at the swap chain's making.
fn proxy_wanted() -> bool {
    std::env::var("LARP_FSR_PROXY").is_ok_and(|v| v.trim() == "1")
}

/// `LARP_FSR_PROXY_ASYNC=1`: the generation runs on AMD's own compute queue,
/// beside the title's next frame (off unless asked: not tried here yet).
fn proxy_async() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_FSR_PROXY_ASYNC").is_ok_and(|v| v.trim() == "1"))
}

/// `LARP_FSR_PROXY_HUDLESS=0`: the colour without the interface is not given
/// to AMD's swap chain (the interface is then generated with the picture).
fn proxy_hudless() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_FSR_PROXY_HUDLESS").map_or(true, |v| v.trim() != "0"))
}

/// `LARP_FSR_PROXY_HDR=1`: an HDR10 back buffer is given to the generation
/// as AMD's swap chain describes it (the PQ curve over the monitor's
/// luminance range, a high dynamic range context), not as generation by
/// hand does (off unless asked: it left blocks of wrong colour here).
fn proxy_hdr() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_FSR_PROXY_HDR").is_ok_and(|v| v.trim() == "1"))
}

/// The creation flags the proxy adds to [`flags`]: high dynamic range for
/// an HDR10 back buffer where asked for ([`proxy_hdr`]), and asynchronous
/// work if asked.
pub(crate) fn proxy_flags(format: DXGI_FORMAT) -> u32 {
    let mut flags = 0;
    if proxy_hdr() && format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active() {
        flags |= HIGH_DYNAMIC_RANGE;
    }
    if proxy_async() {
        flags |= ASYNC_WORKLOADS;
    }
    flags
}

#[derive(PartialEq, Eq)]
struct ProxyKey {
    size: [u32; 2],
    render: [u32; 2],
    format: DXGI_FORMAT,
    flags: u32,
}

/// How many textures hold the colour without the interface for AMD's swap
/// chain: it reads the one a frame names at that frame's present and after
/// (on its own queue with asynchronous work), so the next frames' copies go
/// into others. AMD's sample turns two; one more for a present still in the
/// air.
const HUDLESS_RING: usize = 3;

/// AMD's frame generation swap chain and what it calls: made in place of
/// the plain swap chain, it presents as that one does until a frame is
/// prepared for it ([`Proxy::prepare`]).
pub(crate) struct Proxy {
    /// The swap chain's context.
    handle: ffx::Context,
    generator: Option<(ProxyKey, Context)>,
    /// The swap chain generates: a frame was prepared and none disabled it since.
    armed: bool,
    /// Our copies of the colour without the interface, at rest in the state
    /// of a shader's read outside the pixel stage, and the next to write.
    hudless: Vec<ID3D12Resource>,
    hudless_for: (u64, u32, i32),
    hudless_next: usize,
    /// Whether the last frame prepared had one, as last written to the log.
    hudless_said: Option<bool>,
}

// SAFETY: the runtime's handles and textures of ours, used by whoever holds
// the host's presenter (its lock), under `crate::dlssfg`'s lock.
unsafe impl Send for Proxy {}

impl Proxy {
    /// AMD's swap chain for `hwnd` on `queue`, like `desc`, if asked for and
    /// the runtime makes one; none: the caller makes the plain one.
    pub(crate) fn create(
        factory: *mut c_void,
        queue: &ID3D12CommandQueue,
        hwnd: HWND,
        desc: &DXGI_SWAP_CHAIN_DESC1,
    ) -> Option<(IDXGISwapChain3, Proxy)> {
        if !proxy_wanted() {
            return None;
        }
        if desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM && desc.Format != DXGI_FORMAT_R10G10B10A2_UNORM {
            tracing::warn!(format = desc.Format.0, "FSR proxy: not made for a swap chain of this format");
            return None;
        }
        if let Err(why) = ffx::prepare(ffx::Library::Amd) {
            tracing::warn!("FSR proxy: no FidelityFX runtime ({why}); the plain swap chain is made");
            return None;
        }
        let api = ffx::api(ffx::Library::Amd)?;
        // The provider the fork ran (4.0.0) where the runtime has it, else its own choice.
        let versions = ffx::versions(ffx::Library::Amd, CREATE_SWAP_CHAIN_FOR_HWND);
        let named = versions.iter().find(|(_, name)| name.starts_with("4.0.0")).map(|(id, _)| *id);
        let mut version =
            CreateVersion { header: Header::new(CREATE_SWAP_CHAIN_VERSION), version: SWAP_CHAIN_HEADERS_VERSION };
        let mut provider = ffx::OverrideVersion {
            header: Header { kind: ffx::OVERRIDE_VERSION, next: &mut version.header },
            version_id: named.unwrap_or(0),
        };
        let mut output: *mut c_void = std::ptr::null_mut();
        let mut request = SwapChainForHwnd {
            header: Header {
                kind: CREATE_SWAP_CHAIN_FOR_HWND,
                next: if named.is_some() { &mut provider.header } else { &mut version.header },
            },
            output: &mut output,
            hwnd,
            desc,
            fullscreen_desc: std::ptr::null(),
            factory,
            queue: queue.as_raw(),
        };
        let mut handle: ffx::Context = std::ptr::null_mut();
        // SAFETY: a chain of descriptions that live until the call returns;
        // no allocation callbacks.
        let result = unsafe { (api.create)(&mut handle, &mut request.header, std::ptr::null()) };
        if result != OK || output.is_null() || handle.is_null() {
            tracing::warn!(result, ?versions, "FSR proxy: AMD's swap chain could not be made; the plain one is");
            return None;
        }
        let mut proxy = Proxy {
            handle,
            generator: None,
            armed: false,
            hudless: Vec::new(),
            hudless_for: (0, 0, 0),
            hudless_next: 0,
            hudless_said: None,
        };
        // SAFETY: the runtime returns a reference of ours to its swap chain.
        let chain = unsafe { IDXGISwapChain4::from_raw(output) }.cast::<IDXGISwapChain3>().ok()?;
        let provider = ffx::provider(ffx::Library::Amd, &mut proxy.handle).unwrap_or_else(|| "?".to_owned());
        tracing::info!(
            %provider,
            format = desc.Format.0,
            asynchronous = proxy_async(),
            hudless = proxy_hudless(),
            "FSR proxy: AMD's frame generation swap chain is the window's (LARP_FSR_PROXY=1)"
        );
        Some((chain, proxy))
    }

    /// One of our textures like `source` (the frame's colour without the
    /// interface), the one written longest ago; the caller copies `source`
    /// into it on its list ([`D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE`]
    /// before and after). None: not wanted, or `source` is not like the
    /// swap chain's buffers (`size`, `format`), which AMD's runtime needs.
    pub(crate) fn hudless_slot(
        &mut self,
        source: &ID3D12Resource,
        size: [u32; 2],
        format: DXGI_FORMAT,
        swap_chain: *mut c_void,
    ) -> Option<ID3D12Resource> {
        if !proxy_hudless() {
            return None;
        }
        // SAFETY: a live resource.
        let mut desc = unsafe { source.GetDesc() };
        let key = (desc.Width, desc.Height, desc.Format.0);
        if key != (u64::from(size[0]), size[1], format.0) || desc.MipLevels != 1 || desc.DepthOrArraySize != 1 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::info!(
                    its = format_args!("{}x{} format {} mips {}", desc.Width, desc.Height, desc.Format.0, desc.MipLevels),
                    swap_chain = format_args!("{}x{} format {}", size[0], size[1], format.0),
                    "FSR proxy: the colour without the interface is not like the swap chain's buffers; not given"
                )
            });
            return None;
        }
        if self.hudless.len() != HUDLESS_RING || self.hudless_for != key {
            // The swap chain may still read the old ones.
            self.disable(swap_chain);
            self.hudless.clear();
            desc.Alignment = 0;
            desc.Flags = D3D12_RESOURCE_FLAG_NONE;
            self.hudless = (0..HUDLESS_RING)
                .map_while(|_| crate::dlssfg::texture(&desc, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE))
                .collect();
            self.hudless_for = key;
            self.hudless_next = 0;
            if self.hudless.len() != HUDLESS_RING {
                self.hudless.clear();
                return None;
            }
        }
        let slot = self.hudless[self.hudless_next].clone();
        self.hudless_next = (self.hudless_next + 1) % HUDLESS_RING;
        Some(slot)
    }

    /// Configures the swap chain's generation for `f` and records the
    /// frame's preparation on `list`; the swap chain generates at the
    /// frame's present. `flags`: the context's creation flags.
    pub(crate) fn prepare(&mut self, list: &ID3D12GraphicsCommandList, f: &Frame, flags: u32) -> Result<(), String> {
        let key = ProxyKey { size: f.size, render: f.render, format: f.format, flags };
        if self.generator.as_ref().is_none_or(|(current, _)| *current != key) {
            // The swap chain may still call the old context.
            self.disable(f.swap_chain);
            self.generator = None;
            let context = Context::make(ffx::Library::Amd, f.size, f.format, f.render, flags)?;
            tracing::info!(
                provider = %context.provider,
                picture = format_args!("{}x{} format {}", f.size[0], f.size[1], f.format.0),
                render = format_args!("{}x{}", f.render[0], f.render[1]),
                flags = format_args!("{flags:#x}"),
                card_memory_mb = context.memory >> 20,
                "FSR proxy: generator context made"
            );
            self.generator = Some((key, context));
        }
        let (_, context) = self.generator.as_ref().ok_or("no generator context")?;
        // After a gap (disabled, or just made) the context's history is of
        // frames long gone: it starts anew.
        let f = &Frame { reset: f.reset || !self.armed, ..*f };
        context.prepare(list, f, Some(flags & ASYNC_WORKLOADS != 0))?;
        self.armed = true;
        let hudless = f.hudless.is_some();
        if self.hudless_said.replace(hudless) != Some(hudless) {
            tracing::info!(hudless, "FSR proxy: frames prepared with the colour without the interface or without it");
        }
        Ok(())
    }

    /// Whether the swap chain generates at the next present.
    pub(crate) fn is_armed(&self) -> bool {
        self.armed
    }

    /// The swap chain presents the title's frames as they are from here on,
    /// and what it still had to present of generated frames has been
    /// presented when this returns: nothing of its then names the generator
    /// context or our textures.
    pub(crate) fn disable(&mut self, swap_chain: *mut c_void) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let (Some(api), Some((_, generator))) = (ffx::api(ffx::Library::Amd), self.generator.as_ref()) else { return };
        let config = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain,
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: std::ptr::null(),
            generation_callback_context: std::ptr::null_mut(),
            enabled: false,
            allow_async: false,
            hudless: Resource::NONE,
            flags: 0,
            only_generated: false,
            rect: [0; 4],
            frame: generator.next.fetch_add(1, Relaxed),
        };
        let mut handle = generator.handle;
        let wait = Header::new(SWAP_CHAIN_WAIT_FOR_PRESENTS);
        // SAFETY: contexts the runtime made and descriptions that live
        // until the calls return.
        unsafe {
            (api.configure)(&mut handle, &config.header);
            (api.dispatch)(&mut self.handle, &wait);
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        let Some(api) = ffx::api(ffx::Library::Amd) else { return };
        if self.handle.is_null() {
            return;
        }
        let wait = Header::new(SWAP_CHAIN_WAIT_FOR_PRESENTS);
        // SAFETY: the swap chain's context; its presents are waited for
        // before it, the generator context and our textures go (the
        // fields drop after this).
        unsafe {
            (api.dispatch)(&mut self.handle, &wait);
            (api.destroy)(&mut self.handle, std::ptr::null());
        }
    }
}
