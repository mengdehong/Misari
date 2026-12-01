//! Optional VA H.264 playback with DMA-BUFs pinned until their consumers release them.
use crate::{Playback, Wake, clock, notify};
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use std::{
    ffi::{CStr, CString, OsStr, c_char, c_ulong, c_void},
    os::{fd::RawFd, unix::net::UnixStream},
    path::Path,
    ptr::{self, NonNull},
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

type Ptr = *mut c_void;
type Unref = unsafe extern "C" fn(Ptr);
type SinkCallback = extern "C" fn(Ptr, Ptr) -> i32;
type ProbeCallback = extern "C" fn(Ptr, Ptr, Ptr) -> i32;

const STATE_NULL: i32 = 1;
const STATE_PAUSED: i32 = 3;
const STATE_PLAYING: i32 = 4;
const FORMAT_TIME: i32 = 3;
const PARSE_FATAL_ERRORS: i32 = 1 << 0;
const SEEK_FLUSH_ACCURATE: i32 = (1 << 0) | (1 << 1);
const MESSAGE_EOS: i32 = 1 << 0;
const MESSAGE_ERROR: i32 = 1 << 1;
const MESSAGE_TAG: i32 = 1 << 4;
const FLOW_ERROR: i32 = -5;
const BUS_DROP: i32 = 0;
const EVENT_CAPS: i32 = (50 << 8) | (1 << 1) | (1 << 2) | (1 << 3);
const BUFFER: u32 = 1 << 4;
const EVENT_DOWNSTREAM: u32 = 1 << 6;
const ALLOCATION_QUERY: i32 = (140 << 8) | (1 << 1) | (1 << 2);
const QUERY_DOWNSTREAM_PULL: u32 = (1 << 9) | (1 << 13);
const PROBE_DROP: i32 = 0;
const PROBE_OK: i32 = 1;
const TIME_NONE: u64 = u64::MAX;
const MOD_INVALID: u64 = (1 << 56) - 1;
const SDR_TRANSFERS: [i32; 3] = [5, 7, 16]; // BT.709, sRGB, BT.601
const SDR_PRIMARIES: [i32; 3] = [1, 3, 4]; // BT.709, BT.470BG, SMPTE 170M
// Narrow range and BT.601 matrix, with BT.709 transfer and primaries.
const NV12_BT601: &str = "2:4:5:1";
pub const NV12: u32 = u32::from_le_bytes(*b"NV12");
const RGB: [u32; 4] = [
    u32::from_le_bytes(*b"XR24"),
    u32::from_le_bytes(*b"XB24"),
    u32::from_le_bytes(*b"AR24"),
    u32::from_le_bytes(*b"AB24"),
];

pub struct Plane {
    /// Borrowed descriptor, valid for the lifetime of the owning frame.
    pub fd: RawFd,
    pub offset: u32,
    pub stride: u32,
}

/// A native-sized surface held out of the VA pool while a consumer uses it.
pub struct Frame {
    pub size: [u32; 2],
    pub fourcc: u32,
    pub modifier: u64,
    pub planes: Vec<Plane>,
    _buffer: Reference,
    // The buffer returns to GStreamer before its permit is released.
    _permit: Option<Arc<Permit>>,
}

// The only foreign state is an immutable GstBuffer with thread-safe reference counting.
// Keeping it alive prevents the VA pool from reusing the plane descriptors and pixels.
unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

pub struct Video {
    pipeline: Reference,
    clock_sync: Reference,
    rate: Option<Rate>,
    signals: Arc<Signals>,
    playback: Playback,
    playing: bool,
    waiting_for_preroll: bool,
    timeline: Option<clock::Timeline>,
    align: bool,
    reanchor: bool,
    duration: Option<u64>,
    position: Option<u64>,
    preroll_position: Option<u64>,
    period: u64,
}

struct Rate {
    element: Reference,
    fps: u32,
}

impl Video {
    pub fn open(
        path: &Path,
        render_node: &Path,
        formats: &[(u32, u64)],
        playback: Playback,
        wake: &UnixStream,
        nv12_bt601: bool,
        fps: u32,
    ) -> Result<Self> {
        ensure!(
            path.extension().is_some_and(|extension| {
                ["mp4", "m4v", "mov"]
                    .iter()
                    .any(|format| extension.eq_ignore_ascii_case(format))
            }),
            "GStreamer VA playback requires an MP4 or QuickTime container"
        );
        let location = CString::new(path.as_os_str().as_encoded_bytes())?;
        let render_node = render_node
            .canonicalize()
            .context("locating the VA render node")?;
        let api = Api::load()?;
        let decoder = api.va_factory(&render_node, "h264dec")?;
        let vpp = api.va_factory(&render_node, "postproc")?;
        let max_rate = rate_limit(fps)?;
        // SAFETY: factory creation transfers a reference and leaves the element in NULL.
        let has_rate = unsafe {
            api.object((api.gst_element_factory_make)(
                c"videorate".as_ptr(),
                ptr::null(),
            ))
        }
        .is_some();
        let rate_stage = if has_rate {
            format!("videorate name=rate drop-only=true max-rate={max_rate} ! ")
        } else {
            String::new()
        };
        let description = CString::new(format!(
            "filesrc name=source ! qtdemux name=demux demux.video_0 ! h264parse ! {decoder} name=decoder ! \
             capsfilter name=decoder_caps ! {rate_stage}\
             queue max-size-buffers=2 max-size-bytes=0 max-size-time=0 ! \
             clocksync name=pace sync=false ! {vpp} name=vpp ! \
             appsink name=sink max-buffers=1 drop=true enable-last-sample=false wait-on-eos=false sync=false"
        ))?;
        // SAFETY: the pipeline starts in NULL and owns all elements named in the description.
        unsafe {
            let mut error = ptr::null_mut();
            let pipeline = api.object((api.gst_parse_launch_full)(
                description.as_ptr(),
                ptr::null_mut(),
                PARSE_FATAL_ERRORS,
                &mut error,
            ));
            if !error.is_null() {
                bail!("creating GStreamer VA pipeline: {}", api.error(error));
            }
            let pipeline = pipeline.context("creating GStreamer VA pipeline")?;
            let source = api.element(&pipeline, c"source")?;
            let demux = api.element(&pipeline, c"demux")?;
            let decoder = api.element(&pipeline, c"decoder")?;
            let decoder_caps = api.element(&pipeline, c"decoder_caps")?;
            let rate = has_rate
                .then(|| api.element(&pipeline, c"rate"))
                .transpose()?
                .map(|element| Rate { element, fps });
            let clock_sync = api.element(&pipeline, c"pace")?;
            let vpp = api.element(&pipeline, c"vpp")?;
            let sink = api.element(&pipeline, c"sink")?;
            let bus = api
                .object((api.gst_element_get_bus)(pipeline.ptr()))
                .context("getting GStreamer bus")?;

            let (format, caps) = api.output_caps(&vpp, formats, nv12_bt601)?;
            (api.gst_app_sink_set_caps)(sink.ptr(), caps.ptr());
            let input = api.decoder_link_caps(&decoder, &vpp)?;
            (api.g_object_set)(
                decoder_caps.ptr(),
                c"caps".as_ptr(),
                input.ptr(),
                ptr::null::<c_char>(),
            );
            api.adjust_decoder_pool(&decoder, has_rate)?;
            (api.g_object_set)(
                source.ptr(),
                c"location".as_ptr(),
                location.as_ptr(),
                ptr::null::<c_char>(),
            );

            let signals = Arc::new(Signals {
                api,
                format,
                budget: nv12_bt601.then(|| Arc::new(Budget::default())),
                wake: Wake {
                    socket: wake.try_clone()?,
                    render: AtomicBool::new(false),
                },
                pending: Mutex::default(),
            });
            if nv12_bt601 {
                let input = api.pad(&vpp, c"sink")?;
                for (kind, callback) in [
                    (EVENT_DOWNSTREAM, input_caps_event as ProbeCallback),
                    (BUFFER, vpp_input),
                ] {
                    (api.gst_pad_add_probe)(
                        input.ptr(),
                        kind,
                        callback,
                        Signals::context(&signals),
                        Some(destroy),
                    );
                }
            }
            (api.g_signal_connect_data)(
                demux.ptr(),
                c"no-more-pads".as_ptr(),
                no_more_pads as *const c_void,
                Signals::context(&signals),
                Some(closure_destroy),
                0,
            );
            (api.gst_app_sink_set_callbacks)(
                sink.ptr(),
                &SINK_CALLBACKS,
                Signals::context(&signals),
                Some(destroy),
            );
            (api.gst_bus_set_sync_handler)(
                bus.ptr(),
                Some(bus_message),
                Signals::context(&signals),
                Some(destroy),
            );

            let video = Self {
                pipeline,
                clock_sync,
                rate,
                signals,
                playback,
                playing: false,
                waiting_for_preroll: true,
                timeline: None,
                align: false,
                reanchor: true,
                duration: None,
                position: None,
                preroll_position: None,
                period: 1_000_000_000 / 30,
            };
            video.set_state(STATE_PAUSED)?;
            Ok(video)
        }
    }

    pub fn has_audio(&self) -> bool {
        self.signals
            .pending
            .lock()
            .unwrap()
            .tracks
            .is_some_and(|tracks| tracks.audio)
    }

    pub fn position_ns(&self) -> Option<u64> {
        self.position
    }

    pub fn frame_period_ns(&self) -> u64 {
        self.period
    }

    pub fn is_nv12(&self) -> bool {
        self.signals.format.0 == NV12
    }

    pub fn fps(&self) -> Option<u32> {
        self.rate.as_ref().map(|rate| rate.fps)
    }

    pub fn set_fps(&mut self, fps: u32) -> Result<()> {
        let Some(rate) = self.rate.as_mut().filter(|rate| rate.fps != fps) else {
            return Ok(());
        };
        let max_rate = rate_limit(fps)?;
        // SAFETY: the videorate element is live and max-rate accepts a gint during playback.
        unsafe {
            (self.signals.api.g_object_set)(
                rate.element.ptr(),
                c"max-rate".as_ptr(),
                max_rate,
                ptr::null::<c_char>(),
            );
        }
        rate.fps = fps;
        Ok(())
    }

    pub fn playback(&mut self, playback: Playback) -> Result<()> {
        ensure!(
            playback.mute || !self.has_audio(),
            "video audio requires libmpv"
        );
        let was_paused = self.playback.paused;
        self.playback = playback;
        if !was_paused && playback.paused && self.playing {
            self.set_state(STATE_PAUSED)?;
            self.playing = false;
        }
        if was_paused && !playback.paused {
            self.align = self.timeline.is_some();
            self.signals.notify();
        }
        Ok(())
    }

    pub fn synchronize(&mut self, timeline: clock::Timeline) -> Result<()> {
        if self.timeline != Some(timeline) {
            self.timeline = Some(timeline);
            self.align = true;
            self.signals.notify();
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Result<Option<Arc<Frame>>> {
        let (packet, eos) = {
            let mut pending = self.signals.pending.lock().unwrap();
            if let Some(error) = pending.error.take() {
                bail!("GStreamer VA playback: {error}");
            }
            let Some(tracks) = pending.tracks else {
                return Ok(None);
            };
            ensure!(
                tracks.single_video,
                "GStreamer VA playback requires one video track"
            );
            ensure!(
                self.playback.mute || !tracks.audio,
                "video audio requires libmpv"
            );
            (pending.frame.take(), std::mem::take(&mut pending.eos))
        };
        let mut frame = None;
        if let Some(packet) = packet.filter(|sample| !self.waiting_for_preroll || sample.preroll) {
            self.waiting_for_preroll = false;
            self.period = packet.period.unwrap_or(self.period);
            let duplicate =
                !packet.preroll && self.preroll_position.take() == Some(packet.position);
            if packet.preroll {
                self.preroll_position = Some(packet.position);
            }
            self.position = Some(packet.position);
            frame = (!duplicate).then_some(packet.frame);
        }
        if self.waiting_for_preroll {
            ensure!(
                !eos,
                "GStreamer VA stream ended before a video frame was decoded"
            );
            return Ok(None);
        }
        if self.duration.is_none() {
            self.duration = Some(self.duration()?);
        }
        if eos || self.align && (!self.playback.paused || frame.is_some()) {
            self.align = false;
            let duration = self.duration.unwrap();
            let target = self
                .timeline
                .map_or(0, |timeline| clock_position(timeline, duration));
            let delta = self.position.unwrap_or(0).abs_diff(target).min(duration);
            let drift = delta.min(duration - delta);
            if eos || drift > self.period {
                self.seek(target)?;
                return Ok(None);
            }
        }
        if !self.playback.paused && !self.playing {
            if self.reanchor
                && let Some(timeline) = self.timeline.filter(|timeline| timeline.running)
            {
                let duration = self.duration.unwrap();
                let target = clock_position(timeline, duration);
                let position = self.position.unwrap_or(0) % duration;
                let elapsed = (target + duration - position) % duration;
                if elapsed < duration / 2 {
                    // Startup and flushing seeks start a new running-time segment. Let the
                    // sink catch up on its normal clock instead of retaining the seek latency.
                    unsafe {
                        (self.signals.api.gst_element_set_start_time)(self.pipeline.ptr(), elapsed);
                    }
                }
            }
            self.set_state(STATE_PLAYING)?;
            self.playing = true;
            self.reanchor = false;
        }
        Ok(frame)
    }

    fn set_state(&self, state: i32) -> Result<()> {
        if let Some(budget) = &self.signals.budget {
            budget.set_playing(false);
        }
        // SAFETY: the pipeline reference is valid for the complete state transition.
        let api = self.signals.api;
        let result = unsafe {
            // Clocksync in live mode blocks buffers in PAUSED, including the frame for a seek.
            (api.g_object_set)(
                self.clock_sync.ptr(),
                c"sync".as_ptr(),
                i32::from(state == STATE_PLAYING),
                ptr::null::<c_char>(),
            );
            (api.gst_element_set_state)(self.pipeline.ptr(), state)
        };
        if result == 0 {
            let mut pending = self.signals.pending.lock().unwrap();
            bail!(
                "setting GStreamer VA state: {}",
                pending
                    .error
                    .take()
                    .as_deref()
                    .unwrap_or("state change failed")
            );
        }
        if state == STATE_PLAYING
            && let Some(budget) = &self.signals.budget
        {
            budget.set_playing(true);
        }
        Ok(())
    }

    fn duration(&self) -> Result<u64> {
        let mut duration = -1;
        // SAFETY: the preroll has configured the demuxer and duration is writable.
        ensure!(
            unsafe {
                (self.signals.api.gst_element_query_duration)(
                    self.pipeline.ptr(),
                    FORMAT_TIME,
                    &mut duration,
                )
            } != 0
                && duration > 0,
            "GStreamer VA stream has no duration"
        );
        Ok(duration as u64)
    }

    fn seek(&mut self, target: u64) -> Result<()> {
        if self.playing {
            self.set_state(STATE_PAUSED)?;
            self.playing = false;
        } else if let Some(budget) = &self.signals.budget {
            budget.set_playing(false);
        }
        let previous = self.signals.pending.lock().unwrap().frame.take();
        drop(previous);
        self.waiting_for_preroll = true;
        self.reanchor = true;
        self.preroll_position = None;
        // SAFETY: the target is bounded by the positive duration returned by GStreamer.
        ensure!(
            unsafe {
                (self.signals.api.gst_element_seek_simple)(
                    self.pipeline.ptr(),
                    FORMAT_TIME,
                    SEEK_FLUSH_ACCURATE,
                    target as i64,
                )
            } != 0,
            "seeking GStreamer VA stream"
        );
        Ok(())
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        if let Some(budget) = &self.signals.budget {
            budget.set_playing(false);
        }
        // SAFETY: stop the pipeline before releasing it. Each callback owns a Signals reference.
        unsafe {
            (self.signals.api.gst_element_set_state)(self.pipeline.ptr(), STATE_NULL);
        }
        let frame = self.signals.pending.lock().unwrap().frame.take();
        drop(frame);
    }
}

fn clock_position(timeline: clock::Timeline, duration: u64) -> u64 {
    timeline.position(clock::now()) % duration
}

fn rate_limit(fps: u32) -> Result<i32> {
    i32::try_from(fps)
        .ok()
        .filter(|&fps| fps > 0)
        .context("invalid video frame rate limit")
}

#[derive(Clone, Copy)]
struct Tracks {
    single_video: bool,
    audio: bool,
}

struct Packet {
    frame: Arc<Frame>,
    position: u64,
    period: Option<u64>,
    preroll: bool,
}

#[derive(Default)]
struct Pending {
    tracks: Option<Tracks>,
    frame: Option<Packet>,
    error: Option<String>,
    eos: bool,
    input_size: Option<[u32; 2]>,
}

#[derive(Default)]
struct Budget {
    playing: AtomicBool,
    held: AtomicUsize,
    pressure_since: AtomicU64,
    permits: Mutex<Vec<(usize, Weak<Permit>)>>,
    released: Condvar,
}

impl Budget {
    fn set_playing(&self, playing: bool) {
        let _permits = self.permits.lock().unwrap();
        self.pressure_since.store(0, Ordering::Release);
        self.playing.store(playing, Ordering::Release);
        self.released.notify_one();
    }

    fn permit(self: &Arc<Self>, buffer: Ptr) -> Arc<Permit> {
        // Appsink can return the same live buffer for preroll and playback.
        let id = buffer as usize;
        let mut permits = self.permits.lock().unwrap();
        permits.retain(|(_, permit)| permit.strong_count() != 0);
        if let Some(permit) = permits
            .iter()
            .filter(|(key, _)| *key == id)
            .find_map(|(_, permit)| permit.upgrade())
        {
            return permit;
        }
        self.held.fetch_add(1, Ordering::AcqRel);
        let permit = Arc::new(Permit(self.clone()));
        permits.push((id, Arc::downgrade(&permit)));
        permit
    }

    fn skip(&self) -> bool {
        let full =
            || self.playing.load(Ordering::Acquire) && self.held.load(Ordering::Acquire) >= 2;
        if !full() {
            return false;
        }
        let (permits, _) = self
            .released
            .wait_timeout_while(
                self.permits.lock().unwrap(),
                std::time::Duration::from_millis(6),
                |_| full(),
            )
            .unwrap();
        drop(permits);
        if !full() {
            return false;
        }
        let since = self.pressure_since.load(Ordering::Acquire);
        let now = clock::now();
        if since != 0 && now.saturating_sub(since) < 250_000_000 {
            return true;
        }
        // Admit one frame after each stall interval. A concurrent release also admits the frame.
        self.pressure_since
            .compare_exchange(since, now, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            && since == 0
    }
}

struct Permit(Arc<Budget>);

impl Drop for Permit {
    fn drop(&mut self) {
        let _permits = self.0.permits.lock().unwrap();
        self.0.held.fetch_sub(1, Ordering::AcqRel);
        self.0.pressure_since.store(0, Ordering::Release);
        self.0.released.notify_one();
    }
}

struct Signals {
    api: &'static Api,
    format: (u32, u64),
    budget: Option<Arc<Budget>>,
    wake: Wake,
    pending: Mutex<Pending>,
}

impl Signals {
    fn context(signals: &Arc<Self>) -> Ptr {
        Arc::into_raw(signals.clone()).cast_mut().cast()
    }

    fn notify(&self) {
        notify(ptr::from_ref(&self.wake).cast_mut().cast());
    }

    unsafe fn receive(&self, sink: Ptr, preroll: bool) -> i32 {
        let api = self.api;
        let pull = if preroll {
            api.gst_app_sink_try_pull_preroll
        } else {
            api.gst_app_sink_try_pull_sample
        };
        // SAFETY: appsink supplies its own live pointer in the streaming callback.
        let Some(sample) = (unsafe { api.mini(pull(sink, 0)) }) else {
            return 0;
        };
        match unsafe { self.packet(&sample, preroll) } {
            Ok(packet) => {
                let previous = self.pending.lock().unwrap().frame.replace(packet);
                drop(previous);
                self.notify();
                0
            }
            Err(error) => {
                self.fail(error.to_string());
                FLOW_ERROR
            }
        }
    }

    fn fail(&self, error: String) {
        self.pending.lock().unwrap().error.get_or_insert(error);
        self.notify();
    }

    unsafe fn packet(&self, sample: &Reference, preroll: bool) -> Result<Packet> {
        let api = self.api;
        // SAFETY: sample owns its caps, segment and buffer; only their public metadata is read.
        unsafe {
            let caps = (api.gst_sample_get_caps)(sample.ptr());
            let buffer = (api.gst_sample_get_buffer)(sample.ptr());
            let segment = (api.gst_sample_get_segment)(sample.ptr());
            ensure!(
                !buffer.is_null() && !caps.is_null() && !segment.is_null(),
                "incomplete GStreamer sample"
            );
            let structure = (api.gst_caps_get_structure)(caps, 0);
            let format = (api.gst_structure_get_string)(structure, c"drm-format".as_ptr());
            ensure!(!format.is_null(), "video sample has no DRM format");
            let mut modifier = MOD_INVALID;
            let fourcc = (api.gst_video_dma_drm_fourcc_from_string)(format, &mut modifier);
            ensure!(
                (fourcc, modifier) == self.format,
                "video sample changed DRM format"
            );

            let meta = (api.gst_buffer_get_video_meta)(buffer)
                .as_ref()
                .context("video sample has no GstVideoMeta")?;
            let size = [meta.width, meta.height];
            ensure!(
                api.size(structure) == Some(size)
                    && (api.gst_buffer_get_meta)(buffer, (api.gst_video_crop_meta_api_get_type)())
                        .is_null(),
                "unsupported crop or size in GStreamer VA sample"
            );
            let plane_count = if fourcc == NV12 {
                let color = (api.gst_structure_get_string)(structure, c"colorimetry".as_ptr());
                ensure!(
                    !color.is_null() && CStr::from_ptr(color).to_bytes() == NV12_BT601.as_bytes(),
                    "NV12 DMA-BUF needs a narrow BT.601 matrix and BT.709 primaries and transfer"
                );
                ensure!(
                    self.pending.lock().unwrap().input_size == Some(size),
                    "NV12 DMA-BUF changed the decoded raster"
                );
                2
            } else {
                api.color(structure)?;
                1
            };
            ensure!(
                meta.planes == plane_count as u32,
                "unsupported DMA-BUF plane count"
            );
            let planes = (0..plane_count)
                .map(|index| api.plane(buffer, meta.offset[index], meta.stride[index]))
                .collect::<Result<Vec<_>>>()?;
            let info = &*buffer.cast::<Buffer>();
            let position = (api.gst_segment_to_stream_time)(segment, FORMAT_TIME, info.pts);
            ensure!(
                position != TIME_NONE,
                "GStreamer VA sample has no presentation timestamp"
            );
            api.sync_surface(buffer)?;
            let frame = Arc::new(Frame {
                size,
                fourcc,
                modifier,
                planes,
                _buffer: api.mini((api.gst_mini_object_ref)(buffer)).unwrap(),
                _permit: self.budget.as_ref().map(|budget| budget.permit(buffer)),
            });
            Ok(Packet {
                frame,
                position,
                period: (info.duration != TIME_NONE && info.duration > 0).then_some(info.duration),
                preroll,
            })
        }
    }
}

extern "C" fn destroy(context: Ptr) {
    // SAFETY: the foreign registration releases its own Arc once the callback is detached.
    drop(unsafe { Arc::from_raw(context.cast::<Signals>()) });
}

extern "C" fn closure_destroy(context: Ptr, _closure: Ptr) {
    destroy(context);
}

extern "C" fn no_more_pads(demux: Ptr, context: Ptr) {
    // SAFETY: qtdemux owns its pads through the signal; the getter returns a new reference.
    let signals = unsafe { &*context.cast::<Signals>() };
    let api = signals.api;
    let has_pad = |name: &CStr| unsafe {
        api.object((api.gst_element_get_static_pad)(demux, name.as_ptr()))
            .is_some()
    };
    let tracks = Tracks {
        single_video: has_pad(c"video_0") && !has_pad(c"video_1"),
        audio: has_pad(c"audio_0"),
    };
    signals.pending.lock().unwrap().tracks = Some(tracks);
    signals.notify();
}

extern "C" fn bus_message(_bus: Ptr, message: Ptr, context: Ptr) -> i32 {
    // SAFETY: the bus owns the Signals context. GST_BUS_DROP requires the handler to unref the message.
    unsafe {
        let signals = &*context.cast::<Signals>();
        let api = signals.api;
        match (*message.cast::<TypedMiniObject>()).kind {
            MESSAGE_EOS => {
                signals.pending.lock().unwrap().eos = true;
                signals.notify();
            }
            MESSAGE_ERROR => {
                let mut error = ptr::null_mut();
                (api.gst_message_parse_error)(message, &mut error, ptr::null_mut());
                signals.fail(api.error(error));
            }
            MESSAGE_TAG => {
                let mut tags = ptr::null_mut();
                let mut orientation = ptr::null_mut();
                (api.gst_message_parse_tag)(message, &mut tags);
                if let Some(tags) = api.mini(tags)
                    && (api.gst_tag_list_get_string)(
                        tags.ptr(),
                        c"image-orientation".as_ptr(),
                        &mut orientation,
                    ) != 0
                    && !orientation.is_null()
                {
                    if CStr::from_ptr(orientation) != c"rotate-0" {
                        signals.fail("rotated video requires libmpv".into());
                    }
                    (api.g_free)(orientation.cast());
                }
            }
            _ => {}
        }
        (api.gst_mini_object_unref)(message);
    }
    BUS_DROP
}

const SINK_CALLBACKS: AppSinkCallbacks = AppSinkCallbacks {
    eos: None,
    preroll: Some(new_preroll),
    sample: Some(new_sample),
    event: None,
    allocation: Some(propose_allocation),
    reserved: [0; 2],
};

extern "C" fn new_preroll(sink: Ptr, context: Ptr) -> i32 {
    // SAFETY: GStreamer owns a Signals reference for the duration of the callback.
    unsafe { (&*context.cast::<Signals>()).receive(sink, true) }
}

extern "C" fn new_sample(sink: Ptr, context: Ptr) -> i32 {
    // SAFETY: GStreamer owns a Signals reference for the duration of the callback.
    unsafe { (&*context.cast::<Signals>()).receive(sink, false) }
}

extern "C" fn propose_allocation(_sink: Ptr, query: Ptr, context: Ptr) -> i32 {
    // SAFETY: appsink passes a writable allocation query and an owned Signals context.
    unsafe {
        let api = (&*context.cast::<Signals>()).api;
        (api.gst_query_add_allocation_meta)(
            query,
            (api.gst_video_meta_api_get_type)(),
            ptr::null_mut(),
        );
    }
    1
}

extern "C" fn decoder_allocation<const WITH_RATE: bool>(_pad: Ptr, info: Ptr, context: Ptr) -> i32 {
    // SAFETY: the probe runs on the decoder's downstream query reply and borrows a static Api.
    unsafe {
        let api = &*context.cast::<Api>();
        let query = (api.gst_pad_probe_info_get_query)(info);
        if query.is_null()
            || (*query.cast::<TypedMiniObject>()).kind != ALLOCATION_QUERY
            || (api.gst_query_get_n_allocation_pools)(query) != 1
            || (api.gst_mini_object_is_writable)(query) == 0
        {
            return PROBE_OK;
        }
        let mut pool = ptr::null_mut();
        let (mut size, mut min, mut max) = (0, 0, 0);
        (api.gst_query_parse_nth_allocation_pool)(
            query, 0, &mut pool, &mut size, &mut min, &mut max,
        );
        let _pool_ref = api.object(pool);
        if max == 0 && (min == 1 || WITH_RATE && min == 2) {
            // Keep the decoder's minimum and let it grow for videorate and VPP as needed.
            (api.gst_query_set_nth_allocation_pool)(query, 0, pool, size, 0, max);
        }
    }
    PROBE_OK
}

extern "C" fn input_caps_event(_pad: Ptr, info: Ptr, context: Ptr) -> i32 {
    // SAFETY: the pad owns a Signals reference and the serialized event owns its caps.
    unsafe {
        let signals = &*context.cast::<Signals>();
        let api = signals.api;
        let event = (api.gst_pad_probe_info_get_event)(info);
        if event.is_null() || (*event.cast::<TypedMiniObject>()).kind != EVENT_CAPS {
            return PROBE_OK;
        }
        let mut caps = ptr::null_mut();
        (api.gst_event_parse_caps)(event, &mut caps);
        let structure = (api.gst_caps_get_structure)(caps, 0);
        let interlace = (api.gst_structure_get_string)(structure, c"interlace-mode".as_ptr());
        if interlace.is_null()
            || CStr::from_ptr(interlace) != c"progressive"
            || !matches!(
                api.color(structure),
                Ok(Some(Colorimetry {
                    range: 1 | 2,
                    matrix: 3 | 4,
                    transfer: 5,
                    primaries: 1
                }))
            )
        {
            signals.fail("NV12 output requires progressive BT.709 SDR input".into());
            return PROBE_DROP;
        }
        signals.pending.lock().unwrap().input_size = api.size(structure);
    }
    PROBE_OK
}

extern "C" fn vpp_input(_pad: Ptr, info: Ptr, context: Ptr) -> i32 {
    // SAFETY: the buffer probe owns a Signals reference and keeps the buffer and its metadata live.
    let signals = unsafe { &*context.cast::<Signals>() };
    unsafe {
        let api = signals.api;
        let buffer = (api.gst_pad_probe_info_get_buffer)(info);
        if buffer.is_null() {
            return PROBE_OK;
        }
        let size = signals.pending.lock().unwrap().input_size;
        let meta = (api.gst_buffer_get_video_meta)(buffer).as_ref();
        if meta.is_none_or(|meta| size != Some([meta.width, meta.height]))
            || !(api.gst_buffer_get_meta)(buffer, (api.gst_video_crop_meta_api_get_type)())
                .is_null()
        {
            signals.fail("NV12 output requires the full decoded raster without a crop".into());
            return PROBE_DROP;
        }
    }
    if signals.budget.as_ref().is_some_and(|budget| budget.skip()) {
        PROBE_DROP
    } else {
        PROBE_OK
    }
}

struct Reference {
    ptr: NonNull<c_void>,
    unref: Unref,
}

impl Reference {
    fn ptr(&self) -> Ptr {
        self.ptr.as_ptr()
    }
}

impl Drop for Reference {
    fn drop(&mut self) {
        // SAFETY: this reference was transferred or acquired from GStreamer.
        unsafe {
            (self.unref)(self.ptr());
        }
    }
}

// Public ABI prefixes from the GStreamer 1.x headers.
#[repr(C)]
struct MiniObject {
    kind: usize,
    refs: i32,
    lock: i32,
    flags: u32,
    copy: Ptr,
    dispose: Ptr,
    free: Ptr,
    private: u32,
    data: Ptr,
}

#[repr(C)]
struct TypedMiniObject {
    header: MiniObject,
    kind: i32,
}

#[repr(C)]
struct Buffer {
    header: MiniObject,
    pool: Ptr,
    pts: u64,
    dts: u64,
    duration: u64,
}

#[repr(C)]
struct Meta {
    flags: u32,
    info: Ptr,
}

#[repr(C)]
struct VideoMeta {
    meta: Meta,
    buffer: Ptr,
    flags: u32,
    format: i32,
    id: i32,
    width: u32,
    height: u32,
    planes: u32,
    offset: [usize; 4],
    stride: [i32; 4],
}

#[repr(C)]
#[derive(Default)]
struct Colorimetry {
    range: i32,
    matrix: i32,
    transfer: i32,
    primaries: i32,
}

#[repr(C)]
struct AppSinkCallbacks {
    eos: Option<extern "C" fn(Ptr, Ptr)>,
    preroll: Option<SinkCallback>,
    sample: Option<SinkCallback>,
    event: Option<SinkCallback>,
    allocation: Option<extern "C" fn(Ptr, Ptr, Ptr) -> i32>,
    reserved: [usize; 2],
}

#[repr(C)]
struct GError {
    domain: u32,
    code: i32,
    message: *const c_char,
}

macro_rules! bindings {
    ($($lib:ident: $soname:literal { $(fn $name:ident($($arg:ty),* $(; $varargs:tt)?) $(-> $ret:ty)? $(= $symbol:literal)?;)* })*) => {
        struct Api {
            $($lib: Library, $($name: unsafe extern "C" fn($($arg),* $(, $varargs)?) $(-> $ret)?,)*)*
        }

        impl Api {
            fn open() -> Result<Self> {
                // SAFETY: the symbols use the C ABI from the corresponding GStreamer, GLib and libva headers.
                unsafe {
                    $(let $lib = Library::new($soname).with_context(|| format!("loading {}", $soname))?;)*
                    let api = Self {
                        $($($name: *$lib.get(bindings!(@symbol $name $(, $symbol)?))
                            .with_context(|| format!("loading {}", stringify!($name)))?,)* $lib,)*
                    };
                    let mut error = ptr::null_mut();
                    if (api.gst_init_check)(ptr::null_mut(), ptr::null_mut(), &mut error) == 0 {
                        bail!("initializing GStreamer: {}", api.error(error));
                    }
                    Ok(api)
                }
            }
        }
    };
    (@symbol $name:ident) => { concat!(stringify!($name), "\0").as_bytes() };
    (@symbol $name:ident, $symbol:literal) => { concat!($symbol, "\0").as_bytes() };
}

bindings! {
    _core: "libgstreamer-1.0.so.0" {
        fn gst_init_check(Ptr, Ptr, *mut *mut GError) -> i32;
        fn gst_parse_launch_full(*const c_char, Ptr, i32, *mut *mut GError) -> Ptr;
        fn gst_object_unref(Ptr);
        fn gst_mini_object_ref(Ptr) -> Ptr;
        fn gst_mini_object_unref(Ptr);
        fn gst_mini_object_is_writable(Ptr) -> i32;
        fn gst_element_factory_make(*const c_char, *const c_char) -> Ptr;
        fn gst_bin_get_by_name(Ptr, *const c_char) -> Ptr;
        fn gst_element_get_bus(Ptr) -> Ptr;
        fn gst_element_get_static_pad(Ptr, *const c_char) -> Ptr;
        fn gst_pad_get_pad_template_caps(Ptr) -> Ptr;
        fn gst_pad_add_probe(Ptr, u32, ProbeCallback, Ptr, Option<extern "C" fn(Ptr)>) -> c_ulong;
        fn gst_pad_probe_info_get_query(Ptr) -> Ptr;
        fn gst_pad_probe_info_get_event(Ptr) -> Ptr;
        fn gst_pad_probe_info_get_buffer(Ptr) -> Ptr;
        fn gst_event_parse_caps(Ptr, *mut Ptr);
        fn gst_element_set_state(Ptr, i32) -> i32;
        fn gst_element_set_start_time(Ptr, u64);
        fn gst_element_query_duration(Ptr, i32, *mut i64) -> i32;
        fn gst_element_seek_simple(Ptr, i32, i32, i64) -> i32;
        fn gst_bus_set_sync_handler(Ptr, Option<extern "C" fn(Ptr, Ptr, Ptr) -> i32>, Ptr, Option<extern "C" fn(Ptr)>);
        fn gst_message_parse_error(Ptr, *mut *mut GError, *mut *mut c_char);
        fn gst_message_parse_tag(Ptr, *mut Ptr);
        fn gst_tag_list_get_string(Ptr, *const c_char, *mut *mut c_char) -> i32;
        fn gst_query_add_allocation_meta(Ptr, usize, Ptr);
        fn gst_query_get_n_allocation_pools(Ptr) -> u32;
        fn gst_query_parse_nth_allocation_pool(Ptr, u32, *mut Ptr, *mut u32, *mut u32, *mut u32);
        fn gst_query_set_nth_allocation_pool(Ptr, u32, Ptr, u32, u32, u32);
        fn gst_caps_from_string(*const c_char) -> Ptr;
        fn gst_caps_can_intersect(Ptr, Ptr) -> i32;
        fn gst_caps_intersect(Ptr, Ptr) -> Ptr;
        fn gst_caps_normalize(Ptr) -> Ptr;
        fn gst_caps_get_size(Ptr) -> u32;
        fn gst_caps_copy_nth(Ptr, u32) -> Ptr;
        fn gst_caps_get_structure(Ptr, u32) -> Ptr;
        fn gst_structure_get_int(Ptr, *const c_char, *mut i32) -> i32;
        fn gst_structure_get_string(Ptr, *const c_char) -> *const c_char;
        fn gst_sample_get_buffer(Ptr) -> Ptr;
        fn gst_sample_get_caps(Ptr) -> Ptr;
        fn gst_sample_get_segment(Ptr) -> Ptr;
        fn gst_segment_to_stream_time(Ptr, i32, u64) -> u64;
        fn gst_buffer_get_meta(Ptr, usize) -> Ptr;
        fn gst_buffer_find_memory(Ptr, usize, usize, *mut u32, *mut u32, *mut usize) -> i32;
        fn gst_buffer_peek_memory(Ptr, u32) -> Ptr;
        fn gst_memory_get_sizes(Ptr, *mut usize, *mut usize) -> usize;
        fn g_object_get(Ptr, *const c_char; ...);
        fn g_object_set(Ptr, *const c_char; ...);
        fn g_error_free(*mut GError);
        fn g_free(Ptr);
        fn g_signal_connect_data(Ptr, *const c_char, *const c_void, Ptr, Option<extern "C" fn(Ptr, Ptr)>, i32) -> c_ulong;
    }
    _app: "libgstapp-1.0.so.0" {
        fn gst_app_sink_set_caps(Ptr, Ptr);
        fn gst_app_sink_set_callbacks(Ptr, *const AppSinkCallbacks, Ptr, Option<extern "C" fn(Ptr)>);
        fn gst_app_sink_try_pull_preroll(Ptr, u64) -> Ptr;
        fn gst_app_sink_try_pull_sample(Ptr, u64) -> Ptr;
    }
    _video: "libgstvideo-1.0.so.0" {
        fn gst_video_meta_api_get_type() -> usize;
        fn gst_buffer_get_video_meta(Ptr) -> *const VideoMeta;
        fn gst_video_crop_meta_api_get_type() -> usize;
        fn gst_video_colorimetry_from_string(*mut Colorimetry, *const c_char) -> i32;
        fn gst_video_dma_drm_fourcc_from_string(*const c_char, *mut u64) -> u32;
    }
    _allocators: "libgstallocators-1.0.so.0" {
        fn gst_is_dmabuf_memory(Ptr) -> i32;
        fn gst_dmabuf_memory_get_fd(Ptr) -> i32;
    }
    _gstva: "libgstva-1.0.so.0" {
        fn gst_va_buffer_get_surface(Ptr) -> u32;
        fn gst_va_buffer_peek_display(Ptr) -> Ptr;
        fn gst_va_display_get_va_dpy(Ptr) -> Ptr;
    }
    _va: "libva.so.2" {
        fn va_sync_surface(Ptr, u32) -> i32 = "vaSyncSurface";
    }
}

impl Api {
    fn load() -> Result<&'static Self> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| Self::open().map_err(|error| format!("{error:#}")))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    unsafe fn object(&self, raw: Ptr) -> Option<Reference> {
        NonNull::new(raw).map(|ptr| Reference {
            ptr,
            unref: self.gst_object_unref,
        })
    }

    unsafe fn mini(&self, raw: Ptr) -> Option<Reference> {
        NonNull::new(raw).map(|ptr| Reference {
            ptr,
            unref: self.gst_mini_object_unref,
        })
    }

    unsafe fn error(&self, error: *mut GError) -> String {
        // SAFETY: error, when set, is newly allocated by GLib and belongs to this caller.
        unsafe {
            let Some(value) = error.as_ref() else {
                return "unknown GStreamer error".into();
            };
            let message = CStr::from_ptr(value.message).to_string_lossy().into_owned();
            (self.g_error_free)(error);
            message
        }
    }

    unsafe fn element(&self, bin: &Reference, name: &CStr) -> Result<Reference> {
        // SAFETY: bin is a GstPipeline and gst_bin_get_by_name transfers a new reference.
        unsafe { self.object((self.gst_bin_get_by_name)(bin.ptr(), name.as_ptr())) }
            .with_context(|| format!("missing GStreamer element {}", name.to_string_lossy()))
    }

    unsafe fn adjust_decoder_pool(
        &'static self,
        decoder: &Reference,
        has_rate: bool,
    ) -> Result<()> {
        // SAFETY: the decoder owns the pad and the probe's Api outlives the pipeline.
        unsafe {
            let pad = self.pad(decoder, c"src")?;
            let callback: ProbeCallback = if has_rate {
                decoder_allocation::<true>
            } else {
                decoder_allocation::<false>
            };
            (self.gst_pad_add_probe)(
                pad.ptr(),
                QUERY_DOWNSTREAM_PULL,
                callback,
                ptr::from_ref(self).cast_mut().cast(),
                None,
            );
        }
        Ok(())
    }

    fn va_factory(&self, render_node: &Path, suffix: &str) -> Result<String> {
        let node = render_node
            .file_name()
            .and_then(OsStr::to_str)
            .context("invalid VA render node")?;
        ensure!(
            node.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "invalid VA render node name"
        );
        for factory in [format!("va{node}{suffix}"), format!("va{suffix}")] {
            // SAFETY: factory is an ASCII VA name; the registered VA factories expose device-path.
            unsafe {
                let name = CString::new(factory.as_str())?;
                let Some(element) =
                    self.object((self.gst_element_factory_make)(name.as_ptr(), ptr::null()))
                else {
                    continue;
                };
                let mut value: *mut c_char = ptr::null_mut();
                (self.g_object_get)(
                    element.ptr(),
                    c"device-path".as_ptr(),
                    &mut value,
                    ptr::null::<c_char>(),
                );
                if value.is_null() {
                    continue;
                }
                let matches =
                    CStr::from_ptr(value).to_bytes() == render_node.as_os_str().as_encoded_bytes();
                (self.g_free)(value.cast());
                if matches {
                    return Ok(factory);
                }
            }
        }
        bail!(
            "GStreamer VA {suffix} is unavailable on {}",
            render_node.display()
        )
    }

    unsafe fn pad(&self, element: &Reference, name: &CStr) -> Result<Reference> {
        // SAFETY: the element owns its pad, and the getter transfers a new reference.
        unsafe {
            self.object((self.gst_element_get_static_pad)(
                element.ptr(),
                name.as_ptr(),
            ))
        }
        .with_context(|| format!("missing VA {} pad", name.to_string_lossy()))
    }

    unsafe fn template_caps(&self, element: &Reference, name: &CStr) -> Result<Reference> {
        // SAFETY: the template caps getter transfers a new reference.
        unsafe {
            let pad = self.pad(element, name)?;
            self.mini((self.gst_pad_get_pad_template_caps)(pad.ptr()))
                .context("missing VA pad caps")
        }
    }

    unsafe fn decoder_link_caps(&self, decoder: &Reference, vpp: &Reference) -> Result<Reference> {
        // SAFETY: caps are reference-counted, and normalize consumes the fresh intersection.
        unsafe {
            let src = self.template_caps(decoder, c"src")?;
            let sink = self.template_caps(vpp, c"sink")?;
            let common = self
                .mini((self.gst_caps_intersect)(src.ptr(), sink.ptr()))
                .unwrap();
            let drm = self.mini((self.gst_caps_from_string)(
                c"video/x-raw(memory:DMABuf),format=DMA_DRM,interlace-mode=progressive,pixel-aspect-ratio=1/1,multiview-mode=mono".as_ptr(),
            )).unwrap();
            let supported = self
                .mini((self.gst_caps_normalize)((self.gst_caps_intersect)(
                    common.ptr(),
                    drm.ptr(),
                )))
                .unwrap();
            for index in 0..(self.gst_caps_get_size)(supported.ptr()) {
                let structure = (self.gst_caps_get_structure)(supported.ptr(), index);
                let format = (self.gst_structure_get_string)(structure, c"drm-format".as_ptr());
                let mut modifier = MOD_INVALID;
                if !format.is_null()
                    && (self.gst_video_dma_drm_fourcc_from_string)(format, &mut modifier) == NV12
                    && modifier != MOD_INVALID
                {
                    return self
                        .mini((self.gst_caps_copy_nth)(supported.ptr(), index))
                        .context("constructing VA decoder DMA-BUF caps");
                }
            }
            self.mini((self.gst_caps_from_string)(
                c"video/x-raw(memory:VAMemory),interlace-mode=progressive,pixel-aspect-ratio=1/1,multiview-mode=mono".as_ptr(),
            )).context("constructing VA decoder surface caps")
        }
    }

    unsafe fn output_caps(
        &self,
        vpp: &Reference,
        formats: &[(u32, u64)],
        nv12_bt601: bool,
    ) -> Result<((u32, u64), Reference)> {
        let mut formats = formats
            .iter()
            .filter_map(|&(fourcc, modifier)| {
                let rank = if nv12_bt601 {
                    (fourcc == NV12).then_some(0)?
                } else {
                    RGB.iter().position(|&code| code == fourcc)?
                };
                (modifier != MOD_INVALID).then_some((modifier != 0, rank, fourcc, modifier))
            })
            .collect::<Vec<_>>();
        formats.sort_unstable();
        formats.dedup();
        unsafe {
            let template = self.template_caps(vpp, c"src")?;
            for (_, _, fourcc, modifier) in formats {
                let bytes = fourcc.to_le_bytes();
                let name = std::str::from_utf8(&bytes)?;
                let format = if modifier == 0 {
                    name.to_owned()
                } else {
                    format!("{name}:0x{modifier:016x}")
                };
                let mut caps = format!(
                    "video/x-raw(memory:DMABuf),format=DMA_DRM,drm-format=(string){format}"
                );
                if fourcc == NV12 {
                    caps.push_str(",colorimetry=(string)");
                    caps.push_str(NV12_BT601);
                }
                let caps = CString::new(caps)?;
                let caps = self
                    .mini((self.gst_caps_from_string)(caps.as_ptr()))
                    .context("constructing DMA-BUF caps")?;
                if (self.gst_caps_can_intersect)(caps.ptr(), template.ptr()) != 0 {
                    return Ok(((fourcc, modifier), caps));
                }
            }
        }
        let format = if nv12_bt601 { "NV12" } else { "RGB" };
        bail!("no {format} DMA-BUF format shared by GStreamer VA and the presenter")
    }

    unsafe fn plane(&self, buffer: Ptr, offset: usize, stride: i32) -> Result<Plane> {
        // SAFETY: buffer remains alive via its sample during metadata extraction.
        unsafe {
            let mut index = 0;
            let mut length = 0;
            let mut skip = 0;
            ensure!(
                (self.gst_buffer_find_memory)(
                    buffer,
                    offset,
                    1,
                    &mut index,
                    &mut length,
                    &mut skip
                ) != 0
                    && length == 1,
                "invalid DMA-BUF plane offset"
            );
            let memory = (self.gst_buffer_peek_memory)(buffer, index);
            ensure!(
                !memory.is_null() && (self.gst_is_dmabuf_memory)(memory) != 0,
                "video plane is not DMA-BUF memory"
            );
            let fd = (self.gst_dmabuf_memory_get_fd)(memory);
            let mut base = 0;
            (self.gst_memory_get_sizes)(memory, &mut base, ptr::null_mut());
            ensure!(fd >= 0 && stride > 0, "invalid DMA-BUF fd or stride");
            let offset = base
                .checked_add(skip)
                .context("DMA-BUF plane offset overflow")?;
            Ok(Plane {
                fd,
                offset: offset.try_into()?,
                stride: stride as u32,
            })
        }
    }

    unsafe fn size(&self, caps: Ptr) -> Option<[u32; 2]> {
        let mut width = 0;
        let mut height = 0;
        // SAFETY: caps is a live GstStructure and the output pointers are writable.
        (unsafe {
            (self.gst_structure_get_int)(caps, c"width".as_ptr(), &mut width) != 0
                && (self.gst_structure_get_int)(caps, c"height".as_ptr(), &mut height) != 0
        } && width > 0
            && height > 0)
            .then_some([width as u32, height as u32])
    }

    unsafe fn color(&self, caps: Ptr) -> Result<Option<Colorimetry>> {
        // SAFETY: the caller keeps the caps alive. The colorimetry string is borrowed from the structure.
        unsafe {
            let value = (self.gst_structure_get_string)(caps, c"colorimetry".as_ptr());
            if value.is_null() {
                return Ok(None);
            }
            let mut color = Colorimetry::default();
            ensure!(
                (self.gst_video_colorimetry_from_string)(&mut color, value) != 0
                    && SDR_TRANSFERS.contains(&color.transfer)
                    && SDR_PRIMARIES.contains(&color.primaries),
                "unsupported colorimetry in GStreamer VA sample"
            );
            Ok(Some(color))
        }
    }

    unsafe fn sync_surface(&self, buffer: Ptr) -> Result<()> {
        // SAFETY: the buffer pins its VA surface and display. libva requires completion before external reads.
        unsafe {
            let surface = (self.gst_va_buffer_get_surface)(buffer);
            let display = (self.gst_va_buffer_peek_display)(buffer);
            ensure!(
                surface != u32::MAX && !display.is_null(),
                "DMA-BUF has no VA surface"
            );
            let display = (self.gst_va_display_get_va_dpy)(display);
            ensure!(!display.is_null(), "DMA-BUF has no VA display");
            let status = (self.va_sync_surface)(display, surface);
            ensure!(
                status == 0,
                "synchronizing GStreamer VA surface (VAStatus {status:#x})"
            );
        }
        Ok(())
    }
}
