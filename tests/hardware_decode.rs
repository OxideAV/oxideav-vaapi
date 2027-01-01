//! Whole-stream decoding on the GPU: each fixture (8 frames,
//! H.264 and HEVC with B-frames, VP9, AV1) decodes to the frames a
//! software decoder gives (MD5 of each NV12 frame in output order, in
//! `tests/fixtures/*.md5`). Skipped on hosts without a VA-API driver for
//! the codec.
#![cfg(all(
    any(target_os = "linux", target_os = "fullrust"),
    feature = "system-loader",
    feature = "hevc",
    feature = "h264",
    feature = "vp9",
    feature = "av1"
))]

use std::path::Path;

use md5::{Digest, Md5};
use oxideav_vaapi::display::Display;
use oxideav_vaapi::session::{DecodeError, DecodeSession, Planes, SurfaceFormat};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .expect("fixture")
}

fn expected(name: &str) -> Vec<String> {
    String::from_utf8(fixture(name))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// A render node whose driver decodes `profile`, if any.
fn display(profile: i32) -> Option<Display> {
    (128..136).find_map(|n| {
        let d = Display::open_drm(Path::new(&format!("/dev/dri/renderD{n}"))).ok()?;
        d.is_supported(
            oxideav_vaapi::display::VaProfile(profile),
            oxideav_vaapi::sys::entrypoint::VAEntrypointVLD,
        )
        .then_some(d)
    })
}

/// Some drivers advertise the profile but reject small contexts before
/// any compressed data reaches the device. Require the larger stream
/// on those drivers too. Never turn a decode or pixel mismatch into a skip.
fn check_sizes(profile: i32, decode: fn(Display, &str)) {
    let Some(dpy) = display(profile) else {
        return;
    };
    decode(dpy, "wide/");
    let dpy = display(profile).expect("driver available for the larger picture");
    match DecodeSession::new(dpy, profile, SurfaceFormat::Nv12, 128, 72, 10) {
        Ok(session) => decode(session.into_display(), ""),
        Err((_, DecodeError::Unsupported(reason)))
            if reason.starts_with("vaCreateContext 128x72:") =>
        {
            eprintln!("driver rejected the small context after passing 320x192: {reason}");
        }
        Err((_, error)) => panic!("opening the 128x72 session: {error}"),
    }
}

fn annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let mut e = starts.get(k + 1).map_or(data.len(), |n| n - 3);
            while e > s && data[e - 1] == 0 {
                e -= 1;
            }
            &data[s..e]
        })
        .collect()
}

fn ivf(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = u16::from_le_bytes([data[6], data[7]]) as usize;
    while at + 12 <= data.len() {
        let n = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
        out.push(&data[at + 12..at + 12 + n]);
        at += 12 + n;
    }
    out
}

fn digest(width: u32, height: u32, read: impl FnOnce(&mut Planes<'_>)) -> String {
    let (w, h) = (width as usize, height as usize);
    let mut buf = vec![0u8; w * h + ((w + 1) & !1) * h.div_ceil(2)];
    let (luma, chroma) = buf.split_at_mut(w * h);
    let mut planes = Planes::new(luma, w, chroma, (w + 1) & !1);
    read(&mut planes);
    Md5::digest(&buf)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn h264() {
    use oxideav_vaapi::h264::H264Decoder;
    let Some(display) = display(oxideav_vaapi::sys::profile::VAProfileH264High) else {
        return;
    };
    let data = fixture("h264.h264");
    let mut dec = H264Decoder::new(display);
    let mut frames = Vec::new();
    let mut pictures = Vec::new();
    for unit in annexb(&data) {
        pictures.extend(dec.decode([unit]).unwrap());
        for p in pictures.drain(..) {
            frames.push((
                p.poc,
                digest(p.crop.2, p.crop.3, |planes| dec.read(&p, planes).unwrap()),
            ));
        }
    }
    for p in dec.flush().unwrap() {
        frames.push((
            p.poc,
            digest(p.crop.2, p.crop.3, |planes| dec.read(&p, planes).unwrap()),
        ));
    }
    frames.sort_by_key(|f| f.0);
    assert_eq!(
        frames.into_iter().map(|f| f.1).collect::<Vec<_>>(),
        expected("h264.md5")
    );
}

#[test]
fn hevc() {
    check_sizes(oxideav_vaapi::sys::profile::VAProfileHEVCMain, decode_hevc);
}

fn decode_hevc(display: Display, dir: &str) {
    use oxideav_vaapi::hevc::HevcDecoder;
    let data = fixture(&format!("{dir}hevc.hevc"));
    let mut dec = HevcDecoder::new(display);
    let mut frames = Vec::new();
    let mut pictures = Vec::new();
    for unit in annexb(&data) {
        pictures.extend(dec.decode([unit]).unwrap());
        for p in pictures.drain(..) {
            if p.output {
                let (_, _, w, h) = p.crop;
                frames.push((p.poc, digest(w, h, |planes| dec.read(&p, planes).unwrap())));
            }
        }
    }
    for p in dec.flush().unwrap() {
        let (_, _, w, h) = p.crop;
        frames.push((p.poc, digest(w, h, |planes| dec.read(&p, planes).unwrap())));
    }
    frames.sort_by_key(|f| f.0);
    assert_eq!(
        frames.into_iter().map(|f| f.1).collect::<Vec<_>>(),
        expected(&format!("{dir}hevc.md5"))
    );
}

#[test]
fn vp9() {
    check_sizes(
        oxideav_vaapi::sys::profile::VAProfileVP9Profile0,
        decode_vp9,
    );
}

fn decode_vp9(display: Display, dir: &str) {
    use oxideav_vaapi::vp9::Vp9Decoder;
    let data = fixture(&format!("{dir}vp9.ivf"));
    let mut dec = Vp9Decoder::new(display);
    let mut frames = Vec::new();
    for sample in ivf(&data) {
        if let Some(p) = dec.decode(sample).unwrap() {
            frames.push(digest(p.width, p.height, |planes| {
                dec.read(&p, planes).unwrap()
            }));
        }
    }
    assert_eq!(frames, expected(&format!("{dir}vp9.md5")));
}

#[test]
fn av1() {
    check_sizes(
        oxideav_vaapi::sys::profile::VAProfileAV1Profile0,
        decode_av1,
    );
}

fn decode_av1(display: Display, dir: &str) {
    use oxideav_vaapi::av1::Av1Decoder;
    let data = fixture(&format!("{dir}av1.ivf"));
    let mut dec = Av1Decoder::new(display);
    let mut frames = Vec::new();
    for sample in ivf(&data) {
        if let Some(p) = dec.decode(sample).unwrap() {
            frames.push(digest(p.width, p.height, |planes| {
                dec.read(&p, planes).unwrap()
            }));
        }
    }
    assert_eq!(frames, expected(&format!("{dir}av1.md5")));
}
