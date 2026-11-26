# Security

## Reporting a vulnerability

Please report vulnerabilities privately, through GitHub's private vulnerability
reporting: open the repository's **Security** tab and choose **Report a vulnerability**.
Do not open a public issue for a security problem. If the Security tab has no
**Report a vulnerability** button, open an issue that asks for a private way to report,
with no details of the problem in it.

Say what is affected, how to reproduce it, and which version you tested (the version is
in the window's title bar and the tray tooltip). The discussion stays in the report's
thread. A fix ships as a new release, which installed copies pick up through the
updater.

## Areas that matter most

- **The updater.** Kaleido checks GitHub Releases for a newer version, downloads the
  setup executable to the temporary folder, and runs it silently through a hidden
  PowerShell script before starting Kaleido again. Anything that could make it fetch or
  run a file other than the published installer is a vulnerability.
- **Global hotkeys and the keyboard hook.** Kaleido registers system-wide hotkeys and,
  for the switcher, installs a low-level keyboard hook, which Windows hands every key
  pressed on the PC. The hook only looks for the switcher's keys; anything that would let it leak
  or record other keys is a vulnerability.
- **Files it reads.** Settings, alert pictures and sounds, and media imported into the
  library are parsed by Kaleido or by Windows' decoders on its behalf.
- **Capture exclusion.** Kaleido's own mark, overlay and switcher are kept out of
  capture. A way round that matters.
- **Stream keys and local API.** Stream keys, extra multistream destinations, and optional local automation API tokens
  are stored in `%APPDATA%\Kaleido\settings.txt` (excluded from exported profiles).
  `rtmps://` streams (YouTube, Kick, custom) use Windows Schannel TLS with system root
  certificate validation; `rtmp://` and unencrypted `srt://` streams are not TLS-encrypted. The optional WebSocket/HTTP control
  API binds strictly to `127.0.0.1` (loopback only) and supports an optional bearer/query token.
