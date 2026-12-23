# Wake Up Buddy

Wakes you up if you doze off at your desk.

Wake Up Buddy watches you through a webcam on a Linux desktop. If your eyes stay shut, or your head drops and stays still, it flashes the whole screen and sounds an alarm until you're awake. It's built for long, boring afternoon meetings, and the computer you're working on doesn't have to be the one running it. The camera decides; typing on the Linux machine only ever counts as proof you're awake.

Everything stays on your machine. No frame is ever sent anywhere. The only image ever saved is an optional photo of each doze (off by default).

![The Wake Up Buddy window: live tracking, alarms by hour, the alarm list with photos, and settings](docs/images/window.png)

## What it does

- **Work hours only.** It watches between your start and end of day (8:00–18:00 by default) and switches the camera off outside them.
- **Regular checks.** Every 30 seconds it takes a 1-second burst of 5 frames. During **sleepy time** (13:00–15:00 by default) it checks every 15 seconds.
- **Your own normal.** It finds your face, measures how open your eyes are and how far your head is tilted, and compares them with your own normal from the last 20 minutes. Your normal is learned while you look awake, including while you type.
- **Eyes shut.** Eyes closed in at least 4 of 5 frames, two checks in a row, sets off the alarm.
- **Head down and still.** A head that's lower than your normal (7° by default) and hasn't moved for 3 checks in a row, 15 s apart, also sets it off, whatever your eyes look like. This is the one that works with glasses. All three numbers are settable. Looking down at your phone or notes usually means moving, which resets the count.
- **Typing means awake.** Typing or using the mouse on the Linux machine in the last 20 seconds counts as proof you're awake. No typing proves nothing, so the camera still decides. It only notices *that* you used the keyboard or mouse, never what you typed.
- **Stopping the alarm.** It stops when the camera sees you awake for about 3 seconds, when you click or press a key on the flashing screen, or after 60 seconds. After an alarm it waits 2 minutes before it can ring again.
- **Screen and speakers.** While you're at your desk it keeps the screen from locking. Pick the **sound output** the alarm plays on (for example HDMI, which doesn't go to sleep), or have it play near-silent noise so speakers that sleep on silence stay awake.
- **Three alarms:** **Cat's Paw** (gentle paw taps and a soft bell), **Mother** ("Wake up, lazy head!") and **Nuclear Fallout Warning** (a wailing siren). The flash colours match, and you can set your own message.
- **Trained on you.** A one-minute guided session learns what you look like awake and asleep, and suggests settings to match. See [Training](#training).
- **Tray icon** (a twin-bell alarm clock) with **Open Wake Up Buddy**, **Pause 1 hour**, **Resume**, **Test alarm** and **Quit**.

## The window

Open it from the tray icon, or run `wake-up-buddy window`. Each section folds open and shut. Training and Settings come first, and start open until you've applied a training:

- **Training:** teach it what you look like awake and asleep. See [Training](#training) below.
- **Settings:** see [Settings](#settings) below.
- **Today:** checks, time at your desk, near misses and alarms.
- **Live tracking:** what the last check saw, updated every second: whether your face was found, your head angle against your normal, how far below normal it is, the head-down count so far, how much you moved, eye openness, whether you're typing, the result, and when the next check is. Handy for seeing why it did or didn't ring.
- **Alarms by hour** over the last 30 days, with sleepy time shaded.
- **Alarms:** each one with why it rang, how it was stopped, how long you took to wake, and the photo if photos are on.

The version number is at the top right.

### Voices

Spoken prompts use the built-in robot voice (speech-dispatcher) unless you pick a natural one under **Settings → Voice**. The natural voices come from [Piper](https://github.com/rhasspy/piper) (install it with `pipx install piper-tts`). Each voice downloads once, about 60 MB, the first time you try it, into `~/.local/share/wake-up-buddy/voices/`. Spoken phrases are cached in `~/.cache/wake-up-buddy/speech/`, so the training countdown plays on time.

## Training

Everyone sits differently, so it helps to show Wake Up Buddy what *you* look like awake and asleep. It takes about a minute.

![The Training section](docs/images/training.png)

1. Open the window, expand **Training** and click **Start training** (or run `wake-up-buddy train`).
2. When it asks, sit normally and look at your screen as you would in a meeting. It measures you for 20 seconds.
3. Then pretend you've fallen asleep: let your head drop, close your eyes and keep still. It counts down out loud ("15… 10… 5, 4, 3, 2, 1") so you know when to stop, then says "Done".
4. Back in the window you'll see your head angle, eye openness and how often your face was found in each pose, with suggested settings:
   - **Head down** means your head is more than half-way from your awake angle to your asleep angle.
   - **Still** means moving less than 1.5 times what you wobbled while "asleep" (at least 10%).
   - **Eyes closed** sits half-way between your open and shut eyes. If they read about the same (glasses can do that) it says so and leaves that setting alone.
5. Click **Apply** to use them. Your normal head angle is then remembered across restarts, so it works straight away after a reboot.

The watcher pauses while you train, so it won't ring at your pretend nap. Only the numbers are saved (in `~/.local/state/wake-up-buddy/training.json`), never pictures. If it can't see your face, or your head barely moves, it says so and suggests nothing; try again with your head dropping further.

Until you've applied a training, Training and Settings start open at the top of the window.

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

Open the window and expand **Settings**. Click **Save** (it turns blue when something has changed) and the changes take effect within a couple of seconds, with no restart.

![The Settings section](docs/images/settings.png)

**At the top: when to watch**
- **Check every:** seconds between checks (30 by default).
- **Work hours:** it only watches between these times, and the camera stays off outside them. Untick to watch all day.
- **Sleepy time:** a riskier stretch, after lunch by default, with its own faster check rate.

**Audio**
- **Alarm sound:** Cat's Paw, Mother or Nuclear Fallout Warning. **▶ Try it** plays it for 6 seconds with the flash.
- **Message on the flash:** the words on the flashing screen.
- **Sound output:** where the alarm, voice and clicks play. Pick one that doesn't go to sleep, like HDMI.
- **Voice:** the robot voice or a natural one, for the training prompts and debug speech (see [Voices](#voices)). **▶ Try it** downloads the voice first if needed.
- **Camera click:** a camera click every time the camera looks, so you always know when it's watching. There's no click while the alarm is ringing.
- **Debug:** says each tracking change out loud ("Awake", "Head down, 1 of 3", "No face"). It works straight away without Save, and switches off when Wake Up Buddy restarts.

**Monitoring**
- **Head down and still:** how far below your normal head angle counts as "down", how many checks in a row ring the alarm, and how far apart those checks are. Training suggests the angle for you.
- **Keep speakers awake:** plays near-silent noise so speakers that sleep on silence wake instantly for the alarm.
- **Keep a photo of each doze:** saves one photo per alarm (the most-asleep frame) into the **photo folder**. Nothing else is ever saved.

### The settings file

Everything is stored in `~/.config/wake-up-buddy/config.toml`, including a few settings the window doesn't show. Only the values you change need to be in the file:

```toml
camera_name = "C920"         # part of the webcam's name
interval_s = 30              # seconds between checks
work_start = "08:00"         # off outside work hours
work_end = "18:00"
sleepy_start = "13:00"       # check more often in this range
sleepy_end = "15:00"
sleepy_interval_s = 15
slump_head_deg = 7           # head this far below normal...
slump_checks = 3             # ...and still for this many checks in a row...
slump_followup_s = 15        # ...this far apart rings the alarm
ear_closed_ratio = 0.66      # eyes count as closed below 66% of your normal
alarm_max_s = 60
alarm_sound = "cat_paw"      # cat_paw, mother or nuclear
alarm_message = "WAKE UP!"
audio_device = ""            # sound output name from `pactl list short sinks`; "" = system default
voice = ""                   # Piper voice id such as "en_GB-alba-medium"; "" = robot voice
shutter_enabled = true       # camera click each time the camera looks
```

Metrics are plain CSV files in `~/.local/state/wake-up-buddy/`.

To see what every check measured, run it with `WUB_DEBUG=1 wake-up-buddy run`: it prints one line per check.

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
