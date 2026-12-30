# Softbutter review at aeb8057

The baseline was main at `aeb8057107d4648d0a589e504305cd523dc1411a`. Paths and
line numbers refer to that commit. The findings and measurements below describe
the baseline. See [branch results](#branch-results) for the changes and
verification.

**Recommendation — fix X11 delivery, X11 sizing, damage clipping and buffer age
before release.** These failures are reachable through the public API. Address
KMS layout and resource ownership before relying on that feature. Treat the
measurements below as local comparisons.

## Reproduced failures

### 1. High — X11 can leave the last frame queued indefinitely

`src/backends/x11.rs:91–106, 462–551, 671–686`. Both branches enqueue drawing
requests and mark the buffer presented without flushing the connection. If
Softbutter owns the XCB connection, the host's event loop cannot flush it. A
static window can stay blank even after a successful present. The next SHM
acquisition waits for a reply, which happens to send the queued requests.

I used a second connection to read a mapped 64×64 test window, allowing 80 ms
before each read. It was white before drawing, remained white after presenting
RGB (10,20,30), then showed the requested color after the next acquisition.
Flushing after submission fixed the first read after presentation. Flush both
paths, propagate failures and test one present followed by idle time with an
independent observer.

### 2. High — X11 allocates the wrong buffer at widths of 16,384 or more

`src/backends/x11.rs:331–350, 435–437, 593–615`. The multiplication
`width.get() * 4` occurs in u16. A 16,385×2 resize panicked in debug. In
release it succeeded
with a 65,540-byte stride and **2 pixels instead of 32,770**. Both wire and
shared storage use the truncated size. Calculate in checked wide arithmetic
before narrowing, check total length and rounded allocation limits on 32-bit
targets, and reject unsupported sizes. Test widths 16,383, 16,384 and 16,385 in
both profiles.

### 3. High — fully out-of-bounds damage panics on three paths

`src/util.rs:47–59`, `src/backends/x11.rs:506`, `src/backends/win32.rs:415`,
`src/backends/web.rs:358`. A 1×1 rectangle at (3,0) on a 3×2 X11 SHM surface
panicked at line 57. Empty intersections pass through
`NonZeroU32::new(0).expect(...)`. GDI and Web use that exact helper. DXGI
already skips empty intersections. This contradicts `src/lib.rs:367–379` and
`CHANGELOG.md:24–26`. The Windows tests at `win32.rs:681–711` exercise the
separate invalidation helper.

Return `Option<Rect>` and skip empty intersections before issuing requests. Test
all four edges, huge extents, and one valid rectangle followed by one outside.
On X11 the latter panic currently skips recording completion for an already
submitted request.

### 4. High — a discarded frame can poison subsequent partial repaints

`src/lib.rs:334–341`, `src/backends/x11.rs:356–375,453–459`. I presented RGB
(1,2,3), changed one pixel to (5,6,7), dropped that buffer and acquired again.
X11 reported age 1 while returning (5,6,7). A caller updating only a different
region trusts the wrong frame. Wayland returned age 0 as expected.

The same state pattern exists in Web (web.rs:196–202,306–312), GDI
(win32.rs:327–332,396–405), DXGI (dxgi.rs:263–265,348–355), CoreGraphics
(cg.rs:506–510,537–540), KMS (kms.rs:290–308,353–354) and mapped Orbital
(orbital.rs:189–202). Those are source findings. Snapshot the age for the caller
and invalidate stored history on acquisition, restoring it only on success, as
in Wayland. Test abandonment, failed presents and switching from Ignored to
Opaque without resizing. CoreGraphics also saturates age at 255 indefinitely
(cg.rs:560–564), where 0 should signal unknown history.

### 5. High — X11 SHM retains a reply record per frame

`src/backends/x11.rs:672–685`. Calling `sequence_number()` borrows the cookie
and the temporary drops immediately. In x11rb 0.14, `RawCookie::drop` schedules
the sequence in `PendingErrors::in_flight`. Softbutter reconstructs a cookie and
consumes the reply, but never polls events through this wrapper to drain that
heap. The allocation lives with the context even after the surface goes away.

| Scratch variant | First frame visible after present | Live Rust allocation delta at loop iteration 32,770 |
| --- | --- | ---: |
| Original | No | +524,256 B |
| Preserve original cookie until ownership transfer only | No | 0 B |
| Flush only | Yes | +524,256 B |
| Both | Yes | 0 B |

The original retained 524,128 B above its starting allocation after dropping the
surface and released it on context drop. The counter measures live requested
Rust heap bytes, excluding C allocations and shared mappings. Preserve single
ownership of the reply until it is consumed. The scratch control wrapped the
temporary in `ManuallyDrop` before taking the sequence number. Ensure every
pending reply also has a cleanup path. Add a long-run test with one context.

### 6. Medium — coordinate iteration visits padding

`src/lib.rs:613–621,666–673`. A debug Wayland 3×2 buffer had a 16-byte row and
yielded eight coordinates, including x=3 twice. An application indexing a
tightly packed image can read the next row or panic. The raw row methods
explicitly include padding. Limit `pixels_iter()` to the first `width` entries
in each row and test forward and reverse iteration on padded rows.

## Backend findings from source inspection

These were not exercised on their native platforms. The line references below
are under `src/backends/`.

| Priority | Location | Consequence and recommended test or change |
| --- | --- | --- |
| High | kms.rs:294–309,330–349 | Reports width × 4 and exposes the entire allocation. A padded pitch shifts rows and page rounding can expose extra pixels or trip the debug size assertion. Use the selected dumb buffer's pitch and expose exactly pitch × height checked against mapping length. Test a 3×2 layout with 64-byte pitch and a 4096-byte allocation. |
| High | kms.rs:256–263,313–327,415–424 | Framebuffer IDs and dumb handles are never explicitly destroyed. drm 0.15's dumb buffer is Copy and only the mapping unmaps on drop. Repeated resize, failure of the second allocation and surface teardown can accumulate resources while the display fd lives. Add ownership guards, unwind partial creation and retire old objects after scanout moves away. Check outstanding handles through repeated resizes. |
| High | orbital.rs:232–271 and ../util.rs:12–43 | With a 256-wide buffer and 800-wide window, full present takes 800 pixels from a 256-pixel source row. Outside origins can also produce invalid empty ranges. Union endpoints use unchecked addition. Intersect damage with both dimensions of source and destination before union, saturate endpoints and skip empty results. Exercise the wrong-sized-buffer example. |
| Medium | kms.rs:229–254,415–422 | A same-size alpha change returns early. Even on first creation, the legacy add_framebuffer call passes depth 24 and bpp 32 for both formats. drm 0.15 does not pass the requested FourCC through this call. Use explicit format registration and verify plane support or stop advertising premultiplied alpha. See the [kernel format mapping](https://docs.kernel.org/gpu/drm-kms.html#c.drm_mode_legacy_fb_format). |
| Medium | web.rs:205–225 | Readback discards every alpha byte and writes zero. Even opaque pixels become transparent on reuse. Preserve canvas alpha and test opaque and translucent round trips. |
| Medium | web.rs:34–37,137–155 | Context creation always requires Window and Document. An OffscreenCanvas in a worker fails before the handle branch. Resolve the document only for the selector-based Web handle. |
| Medium | win32.rs:44–51,123–138,425–435 | GDI discards the old selected bitmap, then deletes the new one while still selected. [DeleteObject documents failure in this state](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-deleteobject). Restore the previous object as win32/tests.rs:397–405 does. Check SelectObject and BitBlt failures before marking the frame presented and validating the window. Stress resize with forced GDI and count handles. |
| Medium | cg.rs:435–476,698–734 | At five buffers, if every candidate is held, the code deliberately chooses an in-use surface for writing. This can tear under compositor lag and conflicts with the ownership comment at lines 605–607. Prefer backpressure or a recoverable retry when busy. Test with all candidates held. |
| Medium | wayland/buffer.rs:24–62,76–86 and wayland/mod.rs:277–319 | File growth propagates errors, but creation, sealing and mapping still panic. Present discards dispatch and flush errors and records success. Test failed mapping after growth and a disconnected compositor. Preserve recoverable would-block behavior while returning fatal errors. |
| Medium | android.rs:93–121,164–188 | The NDK 0.9 lock guard posts on drop. Dropping an unfinished frame or taking the unsupported-format return path releases that guard and can post untouched native contents. Since the renderer already stages the pixels, consider locking at present and revalidating geometry, or explicitly document and test abandonment. |
| Medium | x11.rs:238–281,646–655,857–868 | The GC is acquired before visual validation. An unsupported visual exits before the surface destructor can free it. Guard the GC until construction succeeds. File descriptor duplication also unwraps resource errors and the actual SHM attach ignores server errors. Test repeated unsupported construction and allocation failure. |
| Medium | x11.rs:468–495 | The wire path sends the entire image in one request and discards server errors. Frames larger than the negotiated maximum can fail. Split by request capacity, account for headers and test a large image with SHM disabled. |
| Medium | win32.rs:55–57,121–137,630–634, cg.rs:612–614, web.rs:381–392 | Configuration can panic on allocation failure or impossible sizes. The Windows stride formula multiplies by 32 in u32 even though bytes fit for larger widths. Validate the complete layout, return errors from fallible native calls and retain the previous configuration on failure. |

## Performance

### Original coordinate iteration took about five times as long as rows

I used a release build on a Ryzen 9 7950X, Linux x86_64, rustc 1.101.0. Each
variant writes the same XOR pattern and verifies every resulting pixel outside
the timed loop. The medians are per draw across 31 batches after two warmups,
rotating execution order. Rows were tightly packed. These are CPU drawing times
only.

| Virtual backend | Pixels | for over pixels_iter | Nested pixel_rows loops | pixels_iter with for_each |
| --- | --- | ---: | ---: | ---: |
| Wayland | 800×600 | 363 µs | 65 µs | 262 µs |
| X11 | 800×600 | 354 µs | 67 µs | 254 µs |
| Wayland | 1920×1080 | 1,469 µs | 279 µs | 1,044 µs |
| X11 | 1920×1080 | 1,498 µs | 285 µs | 1,069 µs |

At 1080p, nested loops saved about 1.2 ms per draw. Add the equal-work
comparison to `benches/buffer.rs:36–71` and show a row-based hot loop in the
docs. The current harness measures acquisition without presentation, accessor
cost, zero fill and a different render workload. It cannot measure presentation
latency, SHM waiting, damage costs or growth during sustained rendering. Add a
separate paced benchmark with fixed dimensions and full versus small damage.

### Other costs worth addressing

- **Android** — `android.rs:116–122,176–186` allocates a staging vector every
  frame and copies the entire stride including padding. At 1080p the payload is
  at least 7.91 MiB per frame, about 475 MiB/s at 60 Hz, excluding
  initialization and reads. Reuse storage and benchmark a bulk copy. The pixel
  layout is already RGBA.
- **Web with atomics** — `web.rs:327–358` copies the whole frame into a
  Uint8Array then constructs a second typed array, even for empty damage. Copy
  directly into a reusable non-shared Uint8ClampedArray and skip conversion when
  no rectangle survives clipping.
- **Windows and KMS** — `win32/dxgi.rs:359–374` and `kms.rs:359–377` allocate a
  vector on ordinary full-frame presents. Special-case one rectangle and reuse
  capacity for multiple rectangles. Cache KMS ENOSYS. KMS also maps and unmaps
  each frame at lines 294–298. Profile persistent mappings once ownership and
  flip lifetimes are correct.
- **Wayland** — `wayland/mod.rs:189–194,219–229` chooses the oldest released
  buffer. If several are free this can invalidate an age-1 fast path, including
  `examples/damage.rs:94–110`. With no releases it allocates fresh backing every
  frame after reaching the cap. Compare most-recent usable selection and count
  allocations under a slow compositor. Preserve the covered-window nonblocking
  behavior.
- **Animation** — `examples/animation.rs:60–72,97–119` generates 60 frames
  synchronously on every size change. Payload alone is about 475 MiB at 1080p
  and 1.85 GiB at 4K, with old and new sets temporarily coexisting. It also
  treats row as x and column as y, and rounds then clamps time, making the first
  and last frame durations unequal. Generate on demand with per-axis lookup
  tables and pace redraws.
- **Raytracer and photo** — `examples/raytracing/world.rs:72–84` scans roughly
  480 spheres per ray, including bounces. A spatial index would address the
  dominant algorithmic cost if interactive rates are a goal. Reuse the
  low-resolution scratch image. `examples/fruit.rs:54–59` repeatedly calls the
  backend accessor for each pixel of a static image. Preconvert once and copy
  visible rows.

## Examples, documentation and CI

1. **Suspend and resume break the example framework.**
   `examples/util/winit_app.rs:205–216` retains state on suspend and asserts it
   is absent on resume. A normal resume fails in debug and repeats
   initialization in release. Reuse state, recreate the surface, tolerate
   repeated events, and guard pre-init dispatch at lines 224 and 242. The README
   example (lines 134–202) uses unreachable branches for redundant events and
   can draw after skipping an initial zero size. Defer drawing until configured.
   The overview at lines 20–25 omits the required resize/configure step.
2. **Raytracer fails on X11, Web and uneven sizes.** I reproduced `NotSupported`
   at `examples/raytracing/main.rs:125` on Xwayland because winit 0.30.13
   rejects Locked. Fall back to Confined or no grab. `game.rs:1,42,175` uses std
   Instant on wasm32-unknown-unknown, whose installed Rust implementation
   panics. Use web_time as the animation does. Lines 59–82 and 108–116 floor the
   reduced dimensions but visit the whole destination. At scale 1, 801×601 needs
   201×151 samples. The code allocates 200×150. The last column bleeds across
   rows and the final row can remain unset, triggering the debug opaque check.
   Round up and handle one-sample dimensions.
3. **Two published Rust examples fail when copied.**
   `src/lib.rs:437–454,719–734` uses immutable buffers and hides setup behind
   diverging expressions. After replacing hidden setup with reachable mutable
   parameters in all ten no_run snippets, these two failed with E0596. Use
   mutable bindings, handle configure results and wrap examples in functions
   with actual arguments. Lines 525–529 write red with zero alpha, incompatible
   with default Opaque.
4. **Platform claims need corrections.** `src/lib.rs:759–763` lists Apple
   premultiplied alpha as both supported and unsupported. The backend accepts
   it. Lines 282–293 list Win32 as no-copy although DXGI copies damage, and
   describe Android swizzling although the channels are already in order.
   `CHANGELOG.md:9` needs to qualify Web zero-copy. `src/lib.rs:184–192` omits
   Windows, Android and KMS from unavailable fetch implementations. The
   offscreen handle link at line 96 targets the ordinary canvas.
   `src/pixel.rs:121–141` forces RGBA field order in rustdoc even on BGRA
   targets. Avoid presenting that as the native C layout.
5. **DRM example can choose unrelated resources.**
   `examples/drm.rs:54–101,134–158` chooses the first CRTC independently of the
   connected output, uses a preferred mode without setting it, and accepts an
   arbitrary event batch as flip completion. Select a compatible active route
   and wait for the matching page flip before drawing again.
6. **CI and coverage.** `.github/workflows/ci.yml:11,31,103–116,150–156` ties
   Linux setup to apt. Use a disposable Fedora environment on GitHub-hosted
   runners for Linux runtime checks. Formatting runs twice
   (19,24). The stable test command gets --lib for an obsolete Rust 1.83
   workaround (125–128). The Linux runtime filter (182–192) skips isolated
   backend jobs. No Linux test currently presents a window. Add isolated Wayland
   and X11 tests for the six reproduced issues above, including the independent
   XCB connection, and a release-profile size boundary check. The DXGI tests at
   `src/backends/win32/tests.rs:38–46,116–155` assert the presenter before
   configure can fall back to GDI. Assert it again after the first successful
   present.

## Baseline verification and limits

Reviewed all 54 tracked files, including 42 Rust files (10,095 lines), all eight
backend implementations, embedded API docs, examples, benchmark, package and
workflow configuration, change history and license text. The JPEG was checked as
an asset by metadata and usage. The existing ignored Cargo.lock was used for
locked checks. This was a technical review, with no licensing or external
attribution audit.

- Linux x86_64 passed cargo fmt --all -- --check, cargo test --all-features (8
  unit tests and 22 doctests passed, one ignored), release library tests (8
  passed), all-target all-feature Clippy with warnings denied, and private-item
  rustdoc with warnings denied. X11-only, Wayland-only and KMS-only library
  checks passed with default features off.
- Windows x86_64 MSVC, macOS arm64 and wasm32-unknown-unknown passed all-target
  cargo check, Clippy and private-item rustdoc. Windows and macOS dev dependency
  alloca initially failed with host GCC. For type checking I used freestanding
  Clang and LLVM archivers, undefining _MSC_VER for that Windows C build. No
  foreign executable was linked or run.
- Android arm64, Redox x86_64, iOS x86_64, FreeBSD x86_64, NetBSD x86_64 and
  Linux i686 passed library checks with RUSTC_BOOTSTRAP=1 and
  -Zbuild-std=std,panic_abort using installed sources. FreeBSD and i686 Linux
  also passed with KMS enabled. Rust 1.88, minimal dependency resolution and
  hosted CI were not run.
- Runtime tests used KWin virtual outputs with Xwayland and private D-Bus, home
  and runtime directories. No live desktop, direct DRM device, physical display,
  browser, phone or non-Linux runtime was tested. X11 tests used MIT-SHM. No
  performance inference about native graphics drivers follows from the virtual
  results.
- The existing Criterion bench ran on both virtual backends with 20 samples, 0.2
  s warmup and 0.6 s measurement. Central estimates for its render test were 416
  µs Wayland and 467 µs X11. Its default window size is implicit. The fixed-size
  comparisons above used the separate timing harness.

Baseline review recorded at 2026-12-30T07:58:55Z.

## Branch results

### Corrections and tradeoffs

- **Frame history and damage.** The public surface tracks consecutive successful
  presents. Acquisition takes that history, and only successful presentation
  restores it. An abandoned buffer, failed present or change of alpha semantics
  makes older contents untrustworthy. This can conservatively require an extra
  full repaint. Coordinate iteration skips padding in both directions. Raw rows
  still expose padding. Damage clipping discards empty intersections, and
  Orbital clips to both image and window bounds.
- **X11.** Both paths flush. Layout arithmetic uses checked byte counts. A
  shared-memory submission retains a single owner for the reply and requires a
  fence before reuse, including after interrupted submission. Visual validation
  precedes GC creation. SHM attachment, file descriptor duplication and wire
  requests report errors. Large wire images use strips checked against the
  server limit. Wire presentation now checks replies, which can add latency on
  remote displays.
- **Windows.** GDI restores the previous bitmap, checks allocation and copy
  results, and flushes the batch before another CPU draw. DXGI checks the mapped
  extent and reuses dirty rectangle storage. Tests verify the actual presenter
  after configuration and check old bitmap handles across 64 sizes.
- **Wayland and Apple.** Wayland prefers the most recent released buffer,
  propagates file, mapping, dispatch and fatal flush failures, and leaves
  temporary socket backpressure to the display owner. It still replaces storage
  when all three buffers are retained. CoreGraphics returns an error when all
  five buffers are held. Callers can retry later. Old ages wrap to unknown.
- **DRM/KMS.** Mapping uses the device pitch and exposes just the requested
  rows. Ownership guards release framebuffer IDs and dumb handles on teardown
  and partial construction. A resized surface retains the old scanout until a
  replacement has been presented and the caller has waited for completion. The
  legacy framebuffer path only advertises opaque and ignored alpha. Dirty
  rectangles reuse capacity and unsupported dirty calls are cached. The example
  selects an active route and waits for its page flip. Persistent mappings
  remain a profiling question.
- **Android and Web.** Android reuses staging storage and delays the native lock
  until presentation. Visible RGBA rows are copied in bulk. A native guard still
  posts on release if the OS returns unexpected geometry after locking. Web
  resolves the document only for selector lookup, preserves readback alpha,
  skips empty uploads and reuses a single staging array with atomics.
- **Examples and API docs.** Resume reuses application state and recreates a
  missing surface. The README skips zero-sized redraws, shows configuration and
  iterates visible rows. API snippets use reachable inputs. Pixel fields reflect
  the documentation target. Animation computes each frame on demand, the photo
  converts once, and the raytracer uses a reusable rounded-up image, a bounding
  volume hierarchy, a Web-compatible clock and cursor grab fallback.
- **CI.** Pull requests and pushes to `main` use GitHub-hosted Windows and
  macOS runners. Each Linux job imports a checksum-verified Fedora 45 image
  into WSL 2 on Windows Server 2025. Weston and Xvfb provide isolated displays.
  The stable job also boots a UEFI guest under QEMU. The workflow passed
  actionlint locally. Provisioning and execution on GitHub remain unverified.

### Runtime verification

| Environment | Evidence |
| --- | --- |
| Linux x86_64 | 12 all-feature library tests in both debug and release, 22 doctests passed and one ignored. Formatting, all-target Clippy with warnings denied, and private-item rustdoc with warnings denied passed. X11-only, Wayland-only and KMS with winit defaults passed tests and Clippy. KMS alone passed a library check. |
| Virtual Wayland and X11 | The two opt-in display tests passed separately in debug and release on KWin and Xwayland. They cover frame history, alpha changes, empty and mixed damage, coordinates in both directions, independent X11 readback and all three size boundaries. With MIT-SHM disabled on another Xwayland server, a 4096×1100 frame also submitted successfully. The animation, photo and raytracer examples ran for three seconds each on virtual X11 without an early exit. |
| Native Windows x86_64 MSVC | 16 library tests passed on a private desktop, including DXGI and GDI window readback, minimization, restore, cross-thread submission, damage and bitmap lifetime. The noninteractive SSH session could not supply valid window readback. The temporary scheduled task was removed. Native Clippy passed and 22 doctests passed with one ignored. |
| Raytracer | On Linux and Windows the accelerated and linear searches agreed on nearest hit distance for 4,096 seeded rays, including axis-parallel rays. |
| WebAssembly | Three canvas tests and one dedicated-worker test passed in headless Firefox 162 and Chrome 159 on Linux, both with and without atomics. All 16 executions passed. The tests verify readback alpha, clipped and empty damage, abandoned frames, resize and OffscreenCanvas without a document. |
| UEFI guest | QEMU and OVMF passed 105 GOP pixel comparisons using the shared pixel layout and clipping code. Changing one expected channel in a scratch copy failed at (5,3) on the second pass and produced a nonzero runner exit. This covers emulated firmware graphics only. There is no UEFI window backend. |
| Fedora 45 CI script | The stable script passed locally for all four feature combinations. Xvfb passed both X11 paths with and without MIT-SHM, and headless Weston passed the Wayland tests. |

A separate allocation counter repeated the 64×64 private XCB connection test.
The observer saw RGB (10,20,30) after the first present, before a second
acquisition. At iteration 32,770 the live Rust allocation delta was **0 bytes**,
compared with **+524,256 bytes** on the baseline. This measures requested Rust
heap bytes only.

### Performance checks on this branch

The fixed 800×600 Criterion comparison used 20 samples after 0.2 s warmup and
0.6 s measurement. The paced test alternated full and 32×32 damage, with 10
warmup frames and 60 measured frames per case. Times exclude pacing and pixel
writes for the submission columns. They include acquisition and submission,
which can return before a display updates.

| Virtual backend | Row loop | Coordinate loop | Full submission median | 32×32 submission median |
| --- | ---: | ---: | ---: | ---: |
| Wayland | 184 µs | 262 µs | 16.2 µs | 15.7 µs |
| X11 | 217 µs | 294 µs | 7.4 µs | 7.6 µs |

Rows were faster here. The submission differences are small. The original timing
harness and Criterion use different timed loops, so their absolute values cannot
establish a before-and-after speedup.

### Repeating the checks

The [WebAssembly test instructions](../README.md#automated-browser-tests)
cover browser selection and the separate build with atomics. Local verification
used the installed stable compiler with `RUSTC_BOOTSTRAP=1` to rebuild the
standard library for atomics. CI uses nightly for that build.

Run the display tests and benchmarks only inside disposable virtual sessions.
Start with the live display variables unset. Use the chosen virtual backend for
each benchmark. Run the wire case only on an X server started with `-extension
MIT-SHM`.

```sh
cargo test --all-features
cargo test --all-features --release --lib
cargo test --example raytracing
cargo test --test display -- --ignored --exact wayland
cargo test --test display -- --ignored --exact x11
SOFTBUTTER_TEST_WIRE=1 cargo test --release --test display -- --ignored x11
cargo bench --bench buffer -- render
SOFTBUTTER_BENCH_PRESENT=1 cargo bench --bench buffer
```

### Limits

On Linux x86_64, Rust 1.88.0 passed an all-feature library check with the
existing lockfile and again with a fresh minimum-version dependency resolution
in a separate copy. The Wayland-only build emitted Cargo unused-dependency
warnings for `fastrand` and `tracing`. The all-feature build and Clippy checks
passed.

Cross-checks passed for Windows MSVC, macOS arm64, wasm32 including atomics,
Android arm64, Redox, iOS, FreeBSD, NetBSD and i686 Linux. Android, Redox, iOS,
FreeBSD, NetBSD and i686 Linux used the installed Rust sources and
`-Zbuild-std`, as did the atomics build. Apple and ordinary WebAssembly also
passed all-target Clippy and rustdoc checks. Runtime behavior on Apple, Android,
Redox and BSD platforms, hardware scanout, native compositor pressure, allocation
failure injection and sustained driver resource usage remain unverified. The
KMS test uses a synthetic padded layout. The benchmarks do not measure
input-to-display latency.

Branch verification recorded at 2026-12-30T08:18:19Z.
Browser verification recorded at 2026-12-30T08:26:44Z.
Fedora, browser and UEFI checks recorded at 2026-12-30T08:41:46Z.
