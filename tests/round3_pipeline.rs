//! Round 3 integration tests — exercise the decode pipeline plumbing
//! (config + context + RT-format query) against a real driver.
//!
//! Each test is **skip-friendly**: if `Display::open_drm` returns
//! `Err(VaError::Init { .. })` (no `*_drv_video.so` for the GPU on
//! this box, or no `/dev/dri/renderD128` at all) the test logs and
//! returns. On the dev box this crate is developed on
//! (RTX 5080 + nvidia-vaapi-driver shim) the success path runs and
//! all assertions fire.
//!
//! Tier A goals (all three of these must land before Tier B):
//!
//! 1. `h264_high_decode_config_creates` — `Config::new` works for
//!    `(VAProfileH264High, VAEntrypointVLD)`.
//! 2. `h264_high_decode_context_creates` — config + 1 surface +
//!    context create succeeds at coded size 1920x1088.
//! 3. `h264_high_supports_yuv420_render_target` — query
//!    `VAConfigAttribRTFormat` and assert `VA_RT_FORMAT_YUV420`
//!    (bit 0x01) is set.
#![cfg(feature = "system-loader")]
#![cfg(any(target_os = "linux", target_os = "fullrust"))]

use std::path::Path;

use oxideav_vaapi::sys::{VA_INVALID_ID, VA_RT_FORMAT_YUV420, attrib, entrypoint, profile};
use oxideav_vaapi::{Config, Context, Display, VaError, config};

const RENDER_NODE: &str = "/dev/dri/renderD128";

fn open_display_or_skip() -> Option<Display> {
    if !Path::new(RENDER_NODE).exists() {
        eprintln!("skipping: {RENDER_NODE} not present");
        return None;
    }
    match Display::open_drm(Path::new(RENDER_NODE)) {
        Ok(dpy) => Some(dpy),
        Err(VaError::Init { status, message }) => {
            eprintln!(
                "skipping: vaInitialize failed (no driver for this GPU): \
                 status={status} message='{message}'"
            );
            None
        }
        Err(other) => panic!("Display::open_drm: expected Ok or Err(VaError::Init); got {other:?}"),
    }
}

#[test]
fn h264_high_decode_config_creates() {
    let Some(dpy) = open_display_or_skip() else {
        return;
    };

    let cfg = Config::new(
        &dpy,
        profile::VAProfileH264High,
        entrypoint::VAEntrypointVLD,
        &[],
    )
    .expect("Config::new for (H264High, VLD) on a working VA-API driver");

    // The config id is opaque, but a real VAConfigID is non-zero on
    // every driver we've seen. Spot-check that we got something
    // non-trivially populated.
    assert_ne!(cfg.id(), 0, "vaCreateConfig returned id 0");
    assert_eq!(cfg.profile(), profile::VAProfileH264High);
    assert_eq!(cfg.entrypoint(), entrypoint::VAEntrypointVLD);
}

#[test]
fn h264_high_decode_context_creates() {
    let Some(dpy) = open_display_or_skip() else {
        return;
    };

    let cfg = Config::new(
        &dpy,
        profile::VAProfileH264High,
        entrypoint::VAEntrypointVLD,
        &[],
    )
    .expect("Config::new");

    // 1080-line content is decoded into a 1088-line surface
    // (16-pixel MB alignment). One render target is enough to prove
    // the create path works end-to-end.
    let ctx = Context::new(&dpy, &cfg, 1920, 1088, 1)
        .expect("Context::new for 1920x1088 single-surface H.264 decode context");

    assert_ne!(ctx.id(), 0, "vaCreateContext returned id 0");
    assert_eq!(ctx.dimensions(), (1920, 1088));
    assert_eq!(
        ctx.surfaces().len(),
        1,
        "context should own exactly the one surface we requested"
    );
    assert_ne!(ctx.surfaces()[0], VA_INVALID_ID, "surface id is invalid");
}

#[test]
fn h264_high_supports_yuv420_render_target() {
    let Some(dpy) = open_display_or_skip() else {
        return;
    };

    let value = config::get_attribute(
        dpy.raw(),
        profile::VAProfileH264High,
        entrypoint::VAEntrypointVLD,
        attrib::VAConfigAttribRTFormat,
    )
    .expect("vaGetConfigAttributes(RTFormat) on H264High/VLD")
    .expect("driver should advertise an RTFormat for H264High/VLD");

    assert!(
        value & VA_RT_FORMAT_YUV420 != 0,
        "VAConfigAttribRTFormat = 0x{value:08x} should include \
         VA_RT_FORMAT_YUV420 (0x01) for H.264 High decode"
    );
}

#[test]
fn batch_attributes_preserve_order_and_match_individual_queries() {
    let Some(display) = open_display_or_skip() else {
        return;
    };
    let profile = profile::VAProfileH264High;
    let entry = entrypoint::VAEntrypointVLD;
    let cfg = Config::new(&display, profile, entry, &[]).unwrap();
    let kinds = [
        attrib::VAConfigAttribMaxPictureHeight,
        attrib::VAConfigAttribRTFormat,
        attrib::VAConfigAttribMaxPictureWidth,
    ];
    assert_eq!(cfg.get_attributes([]).unwrap(), []);
    let values = cfg.get_attributes(kinds).unwrap();
    for (kind, value) in kinds.into_iter().zip(values) {
        assert_eq!(cfg.get_attribute(kind).unwrap(), value);
    }
    let supported = cfg.supported_attributes().unwrap();
    for attr in &supported {
        assert_ne!(attr.value, oxideav_vaapi::sys::VA_ATTRIB_NOT_SUPPORTED);
        assert_eq!(cfg.get_attribute(attr.ty).unwrap(), Some(attr.value));
    }
    assert!(
        supported
            .iter()
            .any(|a| a.ty == attrib::VAConfigAttribRTFormat)
    );
    oxideav_vaapi::session::check_decode(
        &display,
        profile,
        oxideav_vaapi::session::SurfaceFormat::Nv12,
        320,
        240,
    )
    .unwrap();
}

#[cfg(feature = "registry")]
#[test]
fn h264_factory_registration_matches_the_driver_and_keeps_software_preferred() {
    use oxideav_core::{CodecId, RuntimeContext};
    let mut ctx = RuntimeContext::new();
    oxideav_vaapi::register(&mut ctx);
    let id = CodecId::new("h264");
    let entries = ctx.codecs.implementations(&id);
    if !oxideav_vaapi::host_supports_codec_decode("h264") {
        assert!(entries.is_empty());
        return;
    }
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert!(entry.make_decoder.is_some());
    assert!(entry.make_encoder.is_none());
    assert!(entry.caps.hardware_accelerated);
    assert_eq!(entry.engine_id, Some("vaapi"));
    assert!(entry.engine_probe.is_some());
    assert_eq!(entry.caps.priority, oxideav_vaapi::H264_DECODE_PRIORITY);
    assert!(entry.caps.priority > oxideav_core::CodecCapabilities::video("software").priority);
}
