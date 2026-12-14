<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork is a lightweight, low-latency, decentralized voice chat app for gaming.

## Features

- Low-latency group voice chat with no account, server, or internet connection required
- Screen sharing and file transfers
- Customizable global push-to-talk shortcuts, with desktop confirmation on Linux
- Echo cancellation, neural network noise suppression, and volume leveling across participants
- Support for Windows, macOS, and Linux

## Troubleshooting

- When members cannot find each other, the room status now identifies whether Bork is checking STUN, contacting the tracker, waiting for another member, or punching a discovered UDP address. Both members must use the exact same invitation and should use the same Bork version.
- Settings → Diagnostics lets you copy a report even when file logging is off. The report includes local and remote IP addresses, so share it only with people you trust. It omits the invitation, room secret, tracker paths and query strings, and local log path.
- Bork logs to stderr by default. Run `bork --log-file` to also write logs for that session. You can then open the log folder from Diagnostics. On Windows the log is `%LocalAppData%\bork\logs\bork.log`. Instances running under the same user share this log. It rotates at 4 MiB and retains one previous copy. The empty `bork.log.lock` file coordinates writes and rotation.
- Windows builds embed the Microsoft WebView2 Evergreen Bootstrapper. If WebView2 installation still fails, use Microsoft's Evergreen Standalone Installer from the [official WebView2 download page](https://developer.microsoft.com/microsoft-edge/webview2/#download-section).
