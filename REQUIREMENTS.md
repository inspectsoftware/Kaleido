# Kaleido requirements

Kaleido's feature list: the product requirements its owner set out on 2026-11-14,
with the state of each item. `DESIGN.md` says how things are built; this file says
what must exist. Where an item says it was checked or measured, that was on the
development laptop: an NVIDIA GPU and an AMD integrated GPU, Windows 10 LTSC 21H2.

Marks: `[x]` done and checked, `[~]` partly there (the note says what is missing),
`[ ]` not started. Update a mark in the same change that lands the feature.

## Product philosophy

1. Recording should take as few clicks as possible.
2. Performance overhead should be practically unnoticeable.
3. Users should never lose footage because of an unexpected crash.
4. Advanced features should exist without overwhelming beginners.
5. Every important operation should be configurable.
6. The software should work exceptionally well without requiring an NVIDIA GPU.
   ShadowPlay's hardware ecosystem is NVIDIA's advantage; Kaleido competes across
   NVIDIA, AMD and Intel.

Two cautions from the owner, which are rules:

- **Do not promise what the machine cannot do.** Offer resolutions, frame rates and
  codecs from what this hardware and encoder really support, not from a fixed list.
- **Game integrations stay clean.** No injecting into protected games, no bypassing
  anti-cheat, no collecting what the game does not authorise.

## Order of work

The owner's priorities: the recording engine is the heart ("if it is unreliable,
nothing else matters"), instant replay is what competes with ShadowPlay, audio
isolation is essential, the library keeps users out of Explorer, and streaming can
wait until the engine is competitive.

1. Never lose footage: crash-safe files, recovery, background running, tray.
2. Audio isolation: separate tracks, then per-application capture.
3. Replay: longer buffers, bookmarks, pause, game folders.
4. Capture sources: window and game capture, region, HDR.
5. Video choices from real capabilities: HEVC, AV1, more frame rates, bitrate.
6. Library: thumbnails, search, trim, delete, favourites.
7. Screenshots: region, window, formats.
8. Audio processing: noise suppression, gate, compressor, push-to-talk.
9. Streaming and scenes.

## 2.1 Recording engine

### Capture sources

- [x] Full monitor capture
- [x] Specific application/window capture: any open window, picked from the source
      list: what the window shows, wherever it is and whatever covers it. When the
      window settles on a new size, capture follows and a running recording goes on
      in a new file. Windows 10 draws a yellow border round a captured window on
      screen (not in the recording); only Windows 11 lets a program turn it off
- [~] Game capture: a game is captured as its window or as the display it runs on,
      and its files are named after it. There is no hook into the game's process,
      by the rule above. Not yet tried with a real fullscreen game
- [~] Borderless fullscreen capture: works through monitor capture; no per-game source
- [~] Exclusive fullscreen capture: expected to work through monitor capture; not tested
- [~] Multiple monitor capture: the main source and up to four more, displays or
      windows (the Sources tile, "Also captured"), each recorded to a file of its own
      with the same sound, on the GPU that drives it, at its own size and frame rate.
      Not in one picture. Tested with one display and a window; three displays and
      NVIDIA's limit on encoders running at once not yet tried
- [x] Region/area capture: a part of a display, marked by dragging on the display
      itself, and recorded at its own size
- [x] Webcam capture: enumerated via Media Foundation without activating camera LEDs;
      selectable as main source, synced extra source, or GPU picture-in-picture overlay
- [x] Capture card input: UVC capture cards appear alongside webcams as camera sources
      with automatic resolution/frame-rate negotiation and optional second audio input
- [x] Browser/window capture: as any other window
- [x] Cursor visibility toggle
- [x] Mouse click visualization: a ring round the pointer at each click, yellow for
      the left button and red for the right. On displays and their parts, not in a
      captured window
- [x] Privacy shield: optional foreground-app guard freezing display capture on the last
      safe frame (with a subtle badge) and hiding keystroke overlays whenever a listed
      password manager or private app is in front
- [x] Keystroke overlay: optional GPU pill in the bottom-left corner showing active keys
      and mouse buttons without keyboard hook injection (auto-hidden under Privacy shield)
- [x] Cursor & click telemetry: optional `<video>.cursor.json` sidecar writing deduplicated
      normalized cursor coordinates and button clicks beside saved recordings and clips
- [x] Transparent window handling: optional GPU backdrop compositing (`Original`, `Solid black`, `Chroma green`) on the Capture page for transparent captured windows
- [x] HDR desktop capture: detects HDR displays via `IDXGIOutput6` and Windows' SDR white
      level, captures scRGB (`R16G16B16A16_FLOAT`) via `DuplicateOutput1`, automatically
      tone-maps to SDR on the GPU when recording SDR, and supports optional 10-bit HDR10
      (BT.2020 PQ P010 + MP4 `colr` box) with HEVC/AV1 and upright capture of rotated displays
- [x] Multi-GPU support: checked on NVIDIA and AMD in one laptop; Intel not yet tested
- [x] Automatic resolution and refresh-rate detection
- [~] Capture source recovery after display changes: when Windows takes the desktop
      away for a moment (a game going fullscreen, a permission prompt, the sign-in
      screen), everything keeps running on the last picture and capture comes back
      in place. When the display changes size, capture starts again and a running
      recording goes on in a new file. Checked with the engine's own test switch;
      not yet with a real change of mode or a real fullscreen game
- [~] Capture exclusion and protected-content handling: a protected screen pauses
      capture with a message and capture resumes after it. Protected video (DRM:
      a film or music service in a browser) is black where Windows blacks it out,
      and nothing else stops: recording and instant replay go on. The window says
      so once when it starts, naming the likely program ("Protected video in Opera
      is black in the recording"), and keeps a quiet mark on the preview while it
      lasts. Displays only: Windows does not say it for a captured window. Not yet
      tried with real protected video. No exclusion list

### Recording controls

- [x] The window opens on **Home**, and its pages (Home, Studio, Live, Library, Settings)
      are along its top. Settings is a page of its own; the gear is gone. Under every page
      the control bar saves a clip, records, pauses, takes a screenshot of the display, the
      window or a region, bookmarks, goes live, puts a scene on air and opens the overlay.
      It pops out into a small window of its own that stays on top of a game (or not,
      unpinned), works while the main window is minimised or in the tray, is never
      recorded or streamed, and comes back where it was after a restart, at the size it
      was given. It moves by any part no control takes and resizes from its edges: wide
      and short, the controls lie in one straight line like the taskbar, leaving out
      instant replay's strip, then their keys, then the words of the least used down to
      their icons as it narrows; tall enough, they stack under a title strip. Home shows what
      is running with its controls, storage, what is new and the newest captures round a
      blueprint of the pipeline whose parts open the pages. Studio and Live are built to
      the redesign
- [x] Start/stop recording
- [x] Pause/resume recording: the paused stretch is left out and the file has no hole
- [x] Instant Replay
- [x] Configurable replay duration: 15 s to 60 min, on a slider in 43 steps: every 15 s to 2:30,
      every 30 s to 10 min, every minute to 20, every 5 minutes to the hour
- [x] Save replay without stopping the buffer
- [x] Manual bookmarks during recording: Alt + B (by default) or the bookmark
      button. Embedded in the MP4 as Nero `udta/chpl` chapter markers (portable across
      PCs and players), preserved and offset across trims, shown on the trim view's
      track, and exportable as CMX 3600 `.edl` markers for Resolve/Premiere
- [x] Voice-spike auto-bookmarking: optional microphone loudness detector (Off / Sensitive
      -18 dB / Normal -12 dB / Loud -6 dB, 350 ms hold, 15 s cooldown) automatically drops
      bookmarks across main and extra sources during shouts/laughter/hype moments
- [~] Automatic recording when a game launches: a setting. A game is a program that
      fills its display, other than a browser or a film player; the recording starts
      when it comes to the front and stops when it ends. The deciding is tested; a
      real game was not tried
- [~] Automatic recording when a specific application launches: for programs the
      user lists, from the moment one comes to the front (not while it runs unseen)
- [x] Recording countdown: off, 3 s or 5 s, for the Record button
- [x] Recording status overlay: a mark in a corner of the screen with the recording's
      time (or, if wanted, that replay is armed). It is seen but not recorded
      (checked on a real display), clicks pass through it, and its corner is a
      setting. A game that takes the whole screen for itself covers it
- [~] In-game overlay menu, as GeForce Experience's Alt + Z: one hotkey (Alt + Z,
      the user's to change) brings up a panel over the game with recording, pause,
      instant replay (save, on and off), screenshot, bookmark, the microphone and
      the output window's programs. Never recorded; works from the tray. Over
      borderless and windowed games only: exclusive fullscreen would need hooking
      the game. Tested off screen; not yet seen on a real screen over a real game
- [~] What Discord sees, picked as Alt + Tab picks a window: hold Win + Alt and press O
      or P (all three the user's to change) and a row comes up over the game with the
      program in front, what is recorded, every window with its program's icon,
      every screen, and pairs side by side (the four used last, and Screen 1 +
      Screen 2); letting go of Win puts the one picked in the output window, and a
      short message says what it shows now. A click picks too; + on one tile, then
      another, shows the two side by side. The overlay and the tray menu open it for
      the mouse. A pick, and the program hotkeys Alt + 1 to 4 and 0, turn the
      output window on, to listed programs, if it was not. Never recorded, never in
      the output window itself. Tested as logic and off screen; the real keyboard
      hook (and Win's Start menu kept shut), and a real Discord share of two side by
      side, are not yet tried
- [x] Background recording: closing the window keeps Kaleido in the tray with replay
      and hotkeys running; it can start with Windows, straight to the tray
- [~] Automatic recovery after application crashes: Windows is asked to start
      Kaleido again in the tray if it crashes or hangs (after a minute of running),
      and a recording cut off by the crash plays up to its last second. The
      registration is checked; a real crash was not staged
- [x] Recording recovery after unexpected shutdown: nothing to recover. A recording
      killed mid-way plays up to its last moment (tested by killing the process)
- [~] Recording session history: the library lists every recording by day and
      program; there is no separate log of sessions
- [x] Automatic file naming
- [x] Configurable recording directories: one folder, with a folder per game or program inside it
- [x] Automatic storage cleanup: optional limit; the oldest Kaleido files go first

### Video configuration

| Feature | Required options | State |
|---|---|---|
| Resolution | 720p, 1080p, 1440p, 4K, 5K, 8K where supported | `[~]` Source, 2160p, 1440p, 1080p, 720p; only sizes below the display's are offered |
| Frame rate | 24, 30, 60, 90, 120, 144, 165, 240 FPS | `[x]` all eight, on any display (the owner asked for 240 to be there). Above the display's own rate the extra frames are repeats, which the setting says. Measured: 240 fps holds at 720p on the NVIDIA GPU and runs at 215 to 240 at 1080p; the AMD integrated GPU's encoder reaches about 200 at 720p |
| Video codec | H.264, HEVC, AV1 | `[x]` all three, each offered only if a hardware encoder exists. AV1 is checked on the NVIDIA GPU; AMD's and Intel's AV1 encoders are not at hand. Windows needs an extra codec to play HEVC or AV1; Kaleido's own thumbnails and trimming work without |
| Container | MP4, MKV, MOV | `[x]` MP4 (fragmented ISO BMFF), MKV (pure-Rust crash-safe EBML/Matroska with H.264/HEVC/AV1, HDR10 colour metadata, named AAC/PCM audio tracks and chapter bookmarks), and QuickTime MOV (`qt  ` brand) for both recordings and clips, all probed and listed in Library |
| Bitrate | Custom and automatic | `[x]` VBR, CQP (constant quality) and CBR rate control; automatic bitrate or custom ceiling from 6 to 100 Mb/s |
| Color | SDR, HDR10 where supported | `[x]` SDR with automatic GPU tone-mapping on HDR displays, plus optional 10-bit HDR10 (BT.2020 PQ + `colr` box) for HEVC/AV1 with automatic SDR fallback |
| Scaling | Bilinear, bicubic, Lanczos | `[x]` GPU Bilinear (`ID3D11VideoProcessor`), Catmull-Rom Bicubic (4-tap HLSL), and Lanczos-3 (6-tap HLSL) separable downscalers on the Capture page |
| Quality | Performance, balanced, quality, lossless | `[x]` Low, Medium, High, and Lossless (near-lossless high-bitrate / CQP 96) for both instant replay and recordings |

- [x] Variable and constant frame rate as separate choices: Constant (CFR) repeats missed slots for editor A/V sync; Variable (VFR) skips stalled frames

## 2.2 Instant Replay

- [x] 15 seconds to 60 minutes configurable replay duration: in memory up to about
      1 GB, in temporary files beyond that
- [~] Adjustable replay buffer quality: shares the recording quality
- [x] Independent audio tracks: the same five tracks as recordings
- [~] Replay buffer pause/resume: on and off only
- [x] Save the previous 30 seconds, minute, 5 minutes, etc.: a setting says how much
      the hotkey saves; the handle under the preview picks the length for the button
- [x] Save multiple replays without restarting the buffer
- [~] Instant replay of several sources at once: each extra source keeps its own
      buffer (in temporary files of its own when long), and the clip hotkey saves the
      same moments of every source, one file each under one time stamp, with the
      source's name after it. A source the graphics card gives no encoder says so and
      the others go on. Checked with a display and a window, not on
      three 2K displays
- [x] Replay bookmarks: a clip carries every bookmark it reaches back to
- [x] Automatic recording segmentation: optional keyframe-aligned file splitting (Off, 5, 15, 30, 60 min) on the Recording page, seamlessly rotating files with zero dropped frames
- [x] Automatic game-specific replay folders
- [~] Replay storage limits: automatic. 1 GB in memory; on disk it always leaves 4 GB
      free. Not yet a setting
- [x] Storage usage indicator
- [~] Buffer health monitoring: encoded frame rate and dropped frames
- [x] Automatic buffer recovery
- [x] Replay preview: click or drag across the live instant-replay buffer bar (the ticks in Studio's instant replay tray and in the control bar, docked or popped out), or click Peek, to decode and preview that point in the replay buffer directly inside the Studio preview, with one click back to live
- [x] Replay trimming: the library's trim view
- [~] Save replay as GIF: from the trim view, the part between the two ends, up to
      30 s, 15 pictures a second, 480 pixels at most. For videos Windows can decode:
      H.264 always, HEVC and AV1 only with Windows' extra codecs
- [x] Save replay as WebM: from the trim view, exports the selection as an AV1 WebM (`DocType = "webm"`) using the GPU AV1 encoder and pure-Rust EBML muxer
- [x] Save replay as MP4

The owner's target workflow: a game launches, the buffer starts by itself, an optional
integration bookmarks the moment, one hotkey saves it with microphone and game sound
on separate tracks.

## 2.3 Audio recording

- [x] System audio capture
- [x] Microphone capture
- [x] Application-specific audio capture: each program's sound is captured on its own
      and sorted onto tracks by program name, or given a track of its own. The lists
      of voice chat and music programs are on the Sound page
- [x] Leaving programs out: a list on the Sound page of programs that are recorded on
      no track and not in the mix, whatever the tracks ("do not record Spotify")
- [x] Multiple simultaneous audio devices: system output, primary microphone, and an
      optional second audio input (extra mic, line-in or capture card audio), each
      selectable on the Sound page
- [~] Independent audio tracks: optional, two ways. Mix + separate: track 1 everything
      mixed, 2 games and other programs, 3 microphone, 4 voice chat, 5 music. Per
      program: 1 the mix, 2 the microphone, then four tracks that the first four
      programs to make sound take, each named after its program and kept for good;
      programs after them are in the mix only. Which program gets which track goes by
      who is heard first, not by a fixed order
- [x] Microphone monitoring: plays the treated microphone onto the default output
      while system loopback excludes Kaleido itself to avoid echo
- [x] Audio gain control
- [x] Noise suppression: Light and Strong spectral subtraction for steady hiss/hum, plus
      AI (RNNoise via `nnnoiseless`) for keyboard clicks and room transients
- [x] Noise gate: three strengths
- [x] Compressor: one setting, "even out loud and quiet"
- [x] Limiter: "never clip", on unless turned off
- [x] Equalizer: bass, voice and treble of the microphone, 6 dB either way
- [x] Voice auto-ducking: optional sidechain ducking (-6 dB or -12 dB) smoothly lowers
      system, game and music audio while you speak on the microphone
- [x] Lossless PCM audio: optional uncompressed 16-bit 48 kHz stereo PCM (`sowt`) tracks
      alongside 128/160/192 kb/s AAC for both recordings and clips
- [x] VST3 plugin support: scans Windows `Common Files\VST3` folders (single-file and
      bundle `.vst3` modules) and hosts an optional stereo 32-bit float VST3 processor on
      the microphone chain
- [x] Push-to-talk: one of seven keys, held; it works in any program
- [x] Push-to-mute
- [x] Audio delay adjustment: the microphone, up to 500 ms
- [~] Audio synchronization correction: by hand, with the microphone delay
- [x] Automatic microphone detection: uses the chosen device or follows Windows' default input
- [x] Device switching without restarting recording: unplugged devices retry every second,
      and Windows default output/input changes are followed automatically
- [~] Audio clipping detection: the meter turns red at full scale
- [x] Per-application volume control: per-program gain sliders (0–200 %) in Sound settings
      and on Studio's sound tracks, each with its live meter, its level dragged and its mute
- [x] Audio track naming: each track of every recording and clip says what it holds
      ("Everything", "Microphone", "Voice chat", "Discord"...), preserved in MP4 `hdlr`
      boxes for players and editors

Essential, in the owner's words: **audio isolation**. Track 1 game, track 2 microphone,
track 3 voice chat, track 4 music, track 5 everything else, so a recording can be
edited without every source mixed together for good.

## 2.4 Streaming

Live streaming is available on the **Stream** settings page and from the **Go live** button
on the control bar under every page. It supports plain RTMP and Windows Schannel encrypted RTMPS, spins up
an independent H.264 CBR + AAC stream encoder whenever local recording/replay uses another
codec (HEVC/AV1), HDR10, lossless PCM, another resolution/fps/bitrate, or VOD-safe muted apps,
and shares the main encoder when settings match.

- [x] Twitch integration: built-in ingest address, stream key, optional VOD-safe muted apps
      list (`apps.stream.mute`) excluding music from the stream mix while keeping it in local
      recordings
- [x] YouTube Live integration: built-in RTMPS ingest address and stream key
- [x] Kick integration: built-in encrypted RTMPS ingest address via Windows Schannel TLS
- [x] Custom RTMP/RTMPS: any `rtmp://` or `rtmps://` server with custom port support
- [x] SRT support: pure-Rust SRT v1.4/1.5 UDP Caller (`srt://host:port[?streamid=...&latency=120]`) with HSv5 handshake, 188-byte MPEG-TS muxer (PAT/PMT/PCR/H.264/AAC-ADTS), NAK retransmission buffer, ACK/ACKACK/keepalive, and automatic reconnect
- [x] Multiple simultaneous streaming destinations: multistream to primary plus comma-separated extra RTMP/RTMPS/SRT destinations (`stream.extra`) sharing one GPU encode with zero extra encoding overhead; each extra one is turned off and on again on the Live page
- [x] Scene management: named multi-layer scenes on the Scenes page (create, switch, delete), persisted in settings, switchable via UI, loopback WebSocket/HTTP API (`switch_scene`) or CLI (`--cmd scene:<name>`)
- [x] Scene transitions: GPU-accelerated Cut, Fade, Slide, and Wipe transitions with configurable duration (150–1000 ms) compositing smoothly from outgoing scene snapshot to live incoming scene
- [x] Source management: ordered z-layer stack per scene (Main capture, solid Color, Image, Text banner, and Browser/Web overlay) with visibility toggles, up/down reordering, and zero-overhead passthrough for single-layer scenes
- [x] Webcam overlays: optional GPU picture-in-picture overlay in any corner with
      rectangle, rounded or circle mask and horizontal mirror, drawn into recordings,
      instant replay, live streams and the Discord output window
- [x] Browser sources: headless Microsoft Edge web/HTML source renderer (`browser.rs`) refreshing URLs and local `.html` files (instant refresh on file change) onto GPU scene layers with clean offline fallback
- [x] Image and video sources: four pictures, animated GIFs or MP4/MOV/WebM video stingers on hotkeys (with optional green-screen chroma key removal), laid over the video for 3, 5 or 10 s in a corner or the middle across recordings, instant replay, live streams and the Discord output window, never on your own screen
- [~] Sounds at a hotkey, heard in the recording and not by the user: four sound
      files (WAV, MP3, M4A) on Ctrl + Alt + 5 to 8 and a volume, mixed into the
      mix track (and the system sound track, with separate tracks) of recordings,
      instant replay and a live stream, never played on the speakers. Not in the
      output window for Discord yet: Discord takes a window's sound from the
      program that owns it. Checked by reading a recording back
- [x] Text overlays: optional persistent GPU text/watermark pill in any corner across
      recordings, instant replay, live streams and Discord output (auto-hidden under
      Privacy shield)
- [x] Chroma key: GPU YCbCr green-screen chroma key with spill suppression for webcam overlays
- [x] Audio mixer: live stream carries the mix of system sound and microphone with optional
      VOD-safe per-app stream exclusions (`apps.stream.mute`) independent of local recording
- [~] Stream health monitoring: live or connecting, and what is being sent, in Mb/s
- [x] Dropped frame monitoring: pictures skipped because the network fell behind
- [x] Automatic reconnection: a lost connection is made again, up to five times in
      a row, and the stream goes on from the next keyframe
- [x] Stream recording while broadcasting: shares one encoder when settings match, or runs
      an independent H.264 CBR stream encoder beside local HEVC/AV1/HDR10/4K recordings
- [x] Stream delay: configurable broadcast delay (Off, 5 s, 15 s, 30 s, 60 s)
- [x] Stream bitrate adaptation: optional adaptive bitrate controller (`stream.adapt`) that steps encoder bitrate down 25% (to a 40% floor) via `ICodecAPI` on network frame skips and smoothly recovers +15% after 20 s of clean delivery
- [x] Stream profiles: independent stream resolution (Source / 1080p / 720p), frame rate
      (30 / 60 fps), and CBR bit rate (4–20 Mb/s), saved inside named Kaleido profiles
- [~] Virtual camera: dynamically probes Windows 11 `mfsensorgroup.dll` (`MFCreateVirtualCamera`)
      without crashing on Windows 10 and reports clear driver-registration status (per-user
      installs without an elevated COM FrameServer driver use Kaleido Output instead)
- [~] Replay integration: instant replay keeps running while live and clips can be
      saved; a replay cannot be played into the stream

## 2.5 Screenshots and visual capture

- [x] Screenshot hotkey: like every hotkey, the user's to change (click it, press
      the new keys)
- [x] Default hotkeys on Alt + one key, for keyboards without an F row: R record,
      T pause, C clip, S screenshot, X window screenshot, B bookmark, Z overlay,
      1-4 and 0 the output window's programs, 5-8 pictures; sounds Ctrl + Alt + 5-8.
      None uses Shift, which with Alt switches the keyboard language. A settings file
      with the old F-key defaults takes the new ones; keys the user set stay
- [x] One switch on the Hotkeys page turns off every hotkey and the switcher's
      keys, so each key reaches the game; the buttons, tray menu and overlay still work
- [x] Screenshot current monitor
- [x] Screenshot active window
- [x] Screenshot selected region: one-off drag-to-snip region screenshot (`Alt + A`
      or Region button on the Screenshot tile) without changing the active recording region;
      screenshots also respect an active capture region
- [x] Copy to clipboard: copy clips/recordings (`CF_HDROP`) or screenshots (`CF_DIB`) from
      the library to paste directly into Discord or chat, plus optional auto-copy for new screenshots
- [x] HDR screenshots: optional 16-bit HDR10 PQ PNG (`64bppRGBA` via WIC) on HDR displays, or automatic tone-mapped SDR PNG/JPEG
- [~] PNG, JPEG and WebP: PNG and JPEG. Windows has no WebP encoder to use
- [x] Lossless screenshot option
- [x] Automatic screenshot organization: into the folder of the program in front
- [x] Screenshot history: the library lists them, with a filter of their own
- [x] Screenshot annotations: built-in quick markup editor (arrows, boxes, translucent highlight, mosaic blur redaction, undo/clear, copy to clipboard, save copy) openable from the Library or automatically after a region snip
- [x] OCR text extraction: on-device Windows WinRT OCR (`Alt + O`, Copy text button on the Screenshot tile, tray menu, the Library's Copy text, or `--cmd ocr`); the Library shows the words found in a picked screenshot copying recognized text straight to the clipboard
- [x] Automatic screenshot naming
- [x] Custom filename templates: `{app}`, `{kind}`, `{date}`, `{time}`, `{res}`, `{fps}`
      tokens on the Files page (blank keeps Kaleido's default name)
- [x] Named profiles & per-game auto-switching: save/load/delete capture and encoding
      profiles without overwriting library favorites, tags, or hotkeys, and map
      `program=Profile` rules to switch automatically when a game comes to the front
- [x] Local automation & hardware decks: optional loopback-only (`127.0.0.1`) RFC 6455
      WebSocket & HTTP JSON control API with optional token auth, plus CLI `--cmd <action>`
      IPC forwarding via `WM_COPYDATA` for Stream Deck, Loupedeck and scripts
- [~] GIF recording: a GIF is made from a saved clip (the trim view), not recorded
      as one

## 2.6 Kaleido Replay Library

Users should not have to dig through Windows folders to find their clips.

- [x] Video thumbnail generation: Kaleido keeps a small picture of each clip and
      recording as it makes it, and uses Windows' thumbnail for other files. Its own
      is needed for HEVC, which Windows cannot decode without an extra codec
- [x] Timeline previews: the library's scrub bar shows the picture at any moment of a
      video Windows can decode, and hovering across a video card in the library lazily
      scrubs a live 384×216 preview with progress indicator
- [x] Grouped multi-source sessions & day timeline: synced extra-source saves group into
      a single card with an angle-count badge and the angles in its details, in a strip
      of every file by day (Today / Yesterday / date)
- [x] Search by filename
- [x] Search by application/game: the folder a file is in is searched
- [x] Search by recording date: written as 2026-11-14
- [x] Filter by duration: under 30 s, 30 s to 5 min, over 5 min
- [x] Filter by resolution: dedicated Format dropdown in Library (`2160p`, `1440p`, `1080p`, `720p`) plus search box
- [x] Filter by FPS: dedicated Format dropdown (`60+ fps`) plus search box
- [x] Filter by codec: dedicated Format dropdown (`H.264`, `HEVC`, `AV1`) plus search box
- [x] Favorite clips
- [x] Tags: the user's own words for a file, typed in its details and found by search
- [x] Collections: the Library's Filters tray lists every tag with its count; a click filters at once
- [x] Filter by bookmarks: the files that have bookmarks
- [x] Clip metadata: kind, program, date, size, length, picture size, frame rate,
      codec, audio tracks
- [x] Video playback: in-app playback with synchronized WASAPI audio, Spacebar toggle,
      mute, seeking, and multi-track audio soloing (reading MP4 track names)
- [x] Shrink for Discord: 1-click GPU target-size re-encoding (10 MB, 25 MB, 50 MB) from
      the library or trim selection
- [x] Basic trimming: a copy of the part between two marks, with every audio track,
      nothing encoded again. It starts on the keyframe at or before the start mark,
      up to 2 s earlier
- [x] Clip deletion: to the Recycle Bin, also with Del in the library (once per press,
      then the file beside it is picked; with nothing picked, nothing); Ctrl C copies
      what is picked, and a right click on a file opens a menu of what can be done to it
- [x] Batch export: Ctrl and a click picks several files; they can be copied to the
      clipboard, copied to a folder, moved to the Recycle Bin or made favorites together
- [x] File integrity verification: "check" reads a video through, every track, and
      says whether it is whole or where it stops
- [x] Duplicate detection: automatic exact byte-size + head/tail FNV-1a content fingerprint grouping with a "Duplicates" filter and 1-click "Pick the extra copies" batch cleanup
- [x] Disk space tracking: the library's total size and the drive's free space

Wanted in particular: a searchable recording timeline, so every recording made while
playing one game can be found without reading file names.
