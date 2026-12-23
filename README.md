# Wake Up Buddy

Wakes you up if you doze off at your desk.

Wake Up Buddy watches you through a webcam on a Linux desktop. If your eyes stay shut, or your head drops and stays still, it flashes the whole screen red and white and sounds a buzzer until you're awake. It's built for long, boring afternoon meetings, and the computer you're working on doesn't have to be the one running it. The camera decides; typing on the Linux machine only ever counts as proof you're awake.

Everything stays on your machine. No frame is ever sent anywhere. The only image ever saved is an optional photo of each doze (off by default).

![The Wake Up Buddy window: live tracking, alarms by hour, the alarm list with photos, and settings](docs/images/window.png)

## What it does

- Every 30 seconds (more often during "sleepy time", 1–3 pm unless you change it) it takes a 1-second burst of 5 frames.
- It finds your face and measures how open your eyes are and how far your head is tilted. It compares these with your own normal from the last 20 minutes.
- Two suspicious bursts in a row (eyes closed in at least 4 of 5 frames, or head down and still) set off the alarm. Looking down at notes or your phone doesn't count, because your eyes are open. A head that's lower than your normal (7° by default) and hasn't moved for 3 checks in a row, 15 s apart, also counts, whatever your eyes look like; all three are settable.
- Typing or using the mouse on the Linux machine counts as proof you're awake. No typing proves nothing, so the camera still decides. It only notices *that* you've used the keyboard, never what you typed.
- The alarm stops when the camera sees you awake for about 3 seconds, when you click or press a key on the flashing screen, or after 60 seconds.
- While you're at your desk it keeps the screen from locking. It can also play near-silent noise so speakers that go to sleep on silence stay awake for the alarm, or you can pick a different **sound output** (such as HDMI) that doesn't go to sleep.
- Three alarms to choose from: **Cat's Paw** (gentle paw taps and a soft bell), **Mother** ("Wake up, lazy head!") and **Nuclear Fallout Warning** (a wailing siren). The flash colours match, and you can set your own message.
- A tray icon gives you **Open Wake Up Buddy**, **Pause 1 hour**, **Resume**, **Test alarm** and **Quit**.
- The Wake Up Buddy window shows checks, time at your desk, near misses, alarms by hour, the alarm list with photos, and settings.

## Requirements

- Linux on a Wayland desktop with wlr-layer-shell (COSMIC, Sway, Hyprland, KDE Plasma…), and a desktop that shows tray icons.
- A webcam. 1080p works best: at 640×480 the eyes are too small to read reliably.
- PipeWire or ALSA for sound.

## Install

Build it (needs Rust and `libclang-dev`, `libxkbcommon-dev`, `libasound2-dev`):

```bash
cargo build --release
```

```bash
install -Dm755 target/release/wake-up-buddy ~/.local/bin/wake-up-buddy
```

The face models are built in, so it's a single file.

Start it at login:

```bash
install -Dm644 systemd/wake-up-buddy.service ~/.config/systemd/user/wake-up-buddy.service
```

```bash
systemctl --user enable --now wake-up-buddy
```

## Check your camera angle first

```bash
wake-up-buddy angle-check --seconds 20
```

Sit as you normally do. Look ahead for 10 seconds, then close your eyes for 10. It prints eye openness and head tilt for each frame, and nothing is saved. Open eyes should read clearly higher than closed eyes (for example about 0.30 against 0.19).

```bash
wake-up-buddy test-alarm
```

That runs the alarm for 10 seconds. Add `--sound cat_paw`, `--sound mother` or `--sound nuclear` to try each one.

## Settings

The window covers the everyday ones: alarm sound and message, photos on or off and their folder, work hours (it switches off outside them, 8:00–18:00 unless you change it), check interval, sleepy time, and keeping the speakers awake. Everything else goes in `~/.config/wake-up-buddy/config.toml`. Only the values you change need to be in the file:

```toml
camera_name = "C920"      # part of the webcam's name
interval_s = 30
ear_closed_ratio = 0.66   # eyes count as closed below 66% of your normal
head_down_deg = 25
alarm_max_s = 60
alarm_sound = "cat_paw"   # cat_paw, mother or nuclear
alarm_message = "WAKE UP!"
```

Metrics are plain CSV files in `~/.local/state/wake-up-buddy/`.

## Models

These run on the CPU through ONNX Runtime and are embedded in the binary:

- YuNet face detector (MIT)
- MediaPipe Face Mesh (Apache-2.0)
- MediaPipe Iris (Apache-2.0)

See [models/LICENSES.md](models/LICENSES.md).

## Licence

MIT. See [LICENSE](LICENSE).

---

If Wake Up Buddy is useful to you, you can [buy me a coffee](https://www.buymeacoffee.com/jonesie).

<a href="https://www.buymeacoffee.com/jonesie"><img src="https://cdn.buymeacoffee.com/buttons/v2/default-yellow.png" alt="Buy Me a Coffee" height="50"></a>
