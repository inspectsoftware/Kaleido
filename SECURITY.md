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
- **The hand-off to Kaleido Suite.** Kaleido starts Kaleido Suite from its install
  folder, or sends file paths by `WM_COPYDATA` to a window of the same user with Suite's
  class name. Anything that makes it start another program or send paths elsewhere is a
  vulnerability.
- **Capture exclusion.** Kaleido's own mark, overlay and switcher are kept out of
  capture. A way round that matters.
- **Stream keys.** Streaming is hidden in the app for now. Its settings keep a stream
  key as plain text in `%APPDATA%\Kaleido\settings.txt`, and the connection is RTMP
  without encryption.
