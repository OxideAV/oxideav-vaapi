# oxideav-vaapi

[![CI](https://github.com/OxideAV/oxideav-vaapi/actions/workflows/ci.yml/badge.svg)](https://github.com/OxideAV/oxideav-vaapi/actions/workflows/ci.yml) [![crates.io](https://img.shields.io/crates/v/oxideav-vaapi.svg)](https://crates.io/crates/oxideav-vaapi) [![docs.rs](https://docs.rs/oxideav-vaapi/badge.svg)](https://docs.rs/oxideav-vaapi) [![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Linux VA-API hardware decode/encode bridge for the [oxideav](https://github.com/OxideAV/oxideav) framework.

## Why a bridge crate?

[VA-API](https://intel.github.io/libva/) is the dominant hardware acceleration interface on Linux for Intel iGPUs and AMD GPUs (via the radeonsi/Mesa driver), and it is also supported on NVIDIA through the `nvidia-vaapi-driver` shim. For codecs the chip supports natively this is **5–50× faster** than software decoding and orders of magnitude more energy-efficient.

This crate is a **thin runtime-loaded bridge** — no compile-time link dependency on `libva`. The library is opened via [`dlsym`](https://crates.io/crates/dlsym) on first use.

## Fallback behaviour

Two distinct failure paths fall back automatically to the pure-Rust codec:

1. **Load failure** — `libva.so.2` or `libva-drm.so.2` not installed, distro without GPU stack, sandboxed environment without `/dev/dri` access. `register()` logs and returns without registering, so the SW codec is the only candidate at dispatch.
2. **Init failure** — `vaInitialize` / `vaCreateConfig` / `vaCreateContext` return a non-zero `VAStatus` for the requested parameters. Common triggers: stream above the driver's max resolution, profile the GPU doesn't accelerate, no compatible DRI render node. The factory returns `Err`; `oxideav_pipeline::make_decoder_with` / `make_encoder_with` (the selection walker over the registry) retries the next-priority impl (typically the SW one).

Pipelines that **require** hardware can opt out of the SW fallback by setting `oxideav_pipeline::CodecPreferences { require_hardware: true, .. }` — selection will then surface the `VAStatus` error instead of degrading silently.

## Platform gating

The whole crate is `#![cfg(target_os = "linux")]`. On macOS / Windows it compiles to an empty rlib; the umbrella `oxideav` crate gates the `register` call behind the same cfg.

## Priority

**Lower numbers win at resolution time.** The H.264 decoder registers at `H264_DECODE_PRIORITY` (150), *behind* the pure-Rust `h264_sw` (100): it is still single-picture I/IDR scope (no DPB, no P/B inter prediction), so it is selected only when a caller opts in via `CodecPreferences::prefer` / `require_hardware`.

## Opt-out

Users who want to force the pure-Rust path globally can pass `--no-hwaccel` to the `oxideav` CLI; this sets `CodecPreferences { no_hardware: true }`, which the pipeline forwards to `make_decoder_with` / `make_encoder_with` so HW factories are skipped at dispatch time. The runtime context still registers VA-API — `oxideav list` shows the `*_vaapi` rows regardless of the flag — only resolution is biased.

## Coverage roadmap

| Codec        | Decode | Encode |
|--------------|--------|--------|
| H.264        | whole stream (`h264::H264Decoder`); registry: IDR-only | depends on host driver (see below) |
| HEVC         | whole stream (`hevc::HevcDecoder`), Main / Main 10 | depends on host driver |
| VP9          | whole stream (`vp9::Vp9Decoder`), profiles 0 / 2 | depends on host driver |
| AV1          | whole stream (`av1::Av1Decoder`), profile 0, film grain (Intel Tiger Lake+, AMD RDNA3+) | depends on host driver |
| VP8          | planned | — |
| MPEG-2       | planned | depends on host driver |
| JPEG         | planned | depends on host driver |
| VVC (H.266)  | planned (Intel Lunar Lake+) | — |

Encode availability is **host-driver dependent**. VA-API exposes
encode only when the underlying driver shim wraps a hardware encoder.
On Intel iGPUs (`iHD`/`i965`) and AMD GPUs (`mesa-va-gallium`) most
codecs land an `EncSlice` entrypoint; on NVIDIA via
`nvidia-vaapi-driver` (NVDEC-only) **no** encode entrypoint is
exposed — see [`Display::is_supported`](#capability-probing) for
the runtime check.

## Decoding front ends

The `h264`, `hevc`, `vp9` and `av1` features (on by default) are
whole-stream VLD decoders on a shared `session::DecodeSession`. Every
header they read — parameter sets, slice headers, picture order counts,
reference picture sets and lists, VP9 uncompressed headers, AV1
sequence / frame headers and tile groups, with the cross-frame state
each keeps — comes from [`oxideav-bitstream`](https://crates.io/crates/oxideav-bitstream);
the bridge never depends on a software codec crate. It translates those
headers into the VA parameter buffers and moves pixels back out.
`tests/va_buffers.rs` pins every buffer they submit, byte for byte,
against golden dumps through a recording libva stand-in (no GPU), and
`tests/hardware_decode.rs` compares the NV12 output of real drivers
against software decoding. HEVC, VP9 and AV1 also run at 320×192,
since a driver can advertise a profile yet reject a 128×72 context.
The smaller streams still run wherever the driver accepts that size.
See the [fixture generation commands](tests/fixtures/wide/README.md).

## Capability probing

This crate's biggest user-facing API is post-init capability probing,
because what VA-API drivers actually do varies dramatically by
vendor / chip / driver version. Three helpers cover the typical
audit:

```rust,no_run
use oxideav_vaapi::{Display, VaProfile};
use oxideav_vaapi::sys::{profile, entrypoint};
use std::path::Path;

let dpy = Display::open_drm(Path::new("/dev/dri/renderD128"))?;

// Single yes/no:
let h264_decode_ok = dpy.is_supported(
    VaProfile(profile::VAProfileH264High),
    entrypoint::VAEntrypointVLD,
);

// Full entrypoint list for a profile:
let h264_entries = dpy.entrypoints(
    VaProfile(profile::VAProfileH264High),
)?;

// All profiles that support a given operation:
let encode_capable = dpy.profiles_with_entrypoint(
    entrypoint::VAEntrypointEncSlice,
)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

The diagnostic `capability_dump` test (`cargo test -p oxideav-vaapi
--test capability_dump -- --ignored --nocapture`) prints the full
`(profile, entrypoint, RTFormat)` matrix and a decode/encode summary
for the loaded driver. On NVIDIA boxes that summary is currently
`encode profile(s): 0`.

## Status

The dlopen bridge, capability probing, the engine probe, and the
codec-id ↔ `VAProfile` family map are in place. H.264 decode is
wired and validated against a black-box decoder binary for I/IDR
pictures; it registers at priority 150 (opt-in, behind the pure-Rust
decoder) on hosts where the driver advertises VLD for any H.264
family profile.

Capability / family-map surface:

- `codec_profiles(codec_id) -> &[i32]` — forward map from codec id to
  the advertised `VAProfile` family values.
- `codec_id_for_profile(raw: i32) -> Option<&'static str>` /
  `codec_id_for_va_profile(VaProfile)` — reverse lookup answering
  "which codec family does this advertised profile belong to?"
  (`Some("h264")` for any H.264 family value, `Some("hevc")` for
  HEVC Main/Main10/Main12/Main444[_10/_12], …; `None` for
  `VAProfileNone` or unknown vendor profiles).
- `EntrypointMatrix` — a pre-built `(profile, [entrypoints])` snapshot
  (`Display::entrypoint_matrix()`) that callers needing several
  capability checks against the same display can consult without
  re-issuing `vaQueryConfigEntrypoints` per pair. Offers
  `is_supported`, `profiles_with_entrypoint`, `entrypoints_for`,
  `any_supports`, `profiles()` — all O(rows), zero FFI. `engine_info`
  builds it once per device; `profiles::host_entrypoint_matrix()` /
  `codec_decode_supported(&matrix, codec_id)` /
  `codec_encode_supported(&matrix, codec_id)` let multi-codec
  pre-flights share one matrix.

Registry adapters for the HEVC, VP9 and AV1 front ends can pre-flight
`codec_decode_supported` the same way, without re-walking the profile
list.

Integration tests are regime-agnostic and pass both against a working
driver (success path — vendor string, profile list, entrypoint set)
and against a no-driver setup (graceful-failure path — `VaError::Init`
carries the driver-supplied message).

## Workspace policy

Calling a system OS / driver API via FFI is the same shape as calling `libc::malloc` — it's the platform, not a copied algorithm. The workspace's clean-room rule (no embedding third-party codec library source) does not apply to this crate.

## License

MIT.
