# Wake Up Buddy — design

*Working name; easy to change.* Date: 2026-12-22

## Intent

The user has trouble staying awake in boring meetings, especially after lunch.
Work meetings happen on his work laptop; next to it sits his Linux desktop
(Pop!_OS / COSMIC, Wayland) with a Logitech C920 webcam. The Linux machine
should watch him through that webcam and, if he looks like he's dozing off
(eyes closed, head nodding), flash its screen and make a sudden noise to wake
him up.

Success: he gets woken within about a minute of nodding off, and it almost
never fires while he's awake.

## Goals

- Runs entirely on the Linux machine; nothing installed on the work laptop.
- Uses the camera for every decision. The Linux keyboard/mouse will be idle
  while he works on the work laptop, so input activity is not a signal.
- Detects closed eyes and a dropped/nodding head.
- Alarm: full-screen flash on the Linux display plus a loud sound through
  the Linux speakers.
- While the camera sees his face, keeps the Linux screen from idling into
  lock/blank (so the flash can be seen). When his face is gone, lets go and
  the normal idle lock happens. (The user confirmed he wants this.)
- Easy to pause (e.g. for an hour) and to see when it last fired.
- Records metrics: how often it checks, what it saw, how often it finds
  him asleep. (Added by the user, 2026-12-22.)
- A dashboard to look at those metrics and change settings. (The user.)
- Optional photo of each doze: off by default; when on, exactly **one photo
  per alarm**, taken from the moment just before the alarm rings, saved to a
  folder he chooses. (The user.)

## Non-goals

- No work-laptop helper, no meeting-app integration, no detection of "in a meeting".
- No use of Linux keyboard/mouse idle time or lock state as a trigger.
- Not keeping the alarm off the work call: the work laptop's mic may hear it. The user
  said that doesn't matter.

## Anti-goals (failures even if it "works")

- False alarms from normal awake behaviour: blinking, looking down at notes
  or a phone, glancing at the work laptop at an angle, leaning back.
- An alarm nobody hears because the speakers were in standby.
- Leaving the Linux screen unlocked after he's walked away.
- Sending pictures of him anywhere, ever.
- Storing any picture other than the one-per-alarm photo, or storing that
  one when the option is off.

## Constraints and facts about this machine

- COSMIC desktop on Wayland. Overlay windows and idle inhibition must go
  through Wayland-friendly means (layer-shell, D-Bus inhibit), not X11 tricks.
- Webcam: C920 PRO HD (V4L2, `/dev/video0` or nearby; the builder should
  pick it by name, not index). The camera is free: work meetings use the
  laptop's camera.
- Audio out: optical S/PDIF to powered speakers that auto-standby.
  Already done (2026-12-22): a WirePlumber rule at
  `~/.config/wireplumber/wireplumber.conf.d/51-no-suspend-optical.conf`
  stops the optical sink suspending. That alone isn't enough: the soundbar
  still sleeps on digital silence (see Speaker keep-alive).
- Must be a single self-contained binary (Rust). RTX 3070 available but not
  needed; CPU inference is enough.

## Approaches considered

1. **On-device face landmarks (chosen).** A face detector + face-landmark
   model gives eye openness (eye aspect ratio) and head pose per frame.
   Free, private, light enough for bursts every 30 s.
2. **Send snapshots to an AI vision model.** More forgiving of odd angles but
   costs money and sends images of him off the machine. Dropped.
3. **Classic OpenCV Haar/dlib.** Weak on closed eyes and head tilt. Dropped.

The user handed the "how" to Claude; option 1 was Claude's pick.

**Language/packaging (The user, 2026-12-22):** self-contained, a single binary;
he suggested Rust or .NET. Claude picked **Rust** (COSMIC itself is Rust, so
tray, Wayland layer-shell and D-Bus crates are mature; .NET's Linux
webcam/tray/overlay story is weak). MediaPipe has no Rust API, so the face
models run through ONNX Runtime (`ort`, statically linked) with the model
files embedded in the binary. System shared libraries (GTK4, gtk4-layer-shell,
ALSA/PipeWire) are acceptable dependencies; everything else is in the binary.

## How it behaves

### Sampling
- Every **30 s**: grab a burst of about **5 frames over ~1 s**. The camera is
  opened for the burst and released between bursts (*Claude's call*: keeps
  the camera light off most of the time and avoids holding the device).
- **No face** in the burst → treat as "away". Release the idle inhibit.
  No alarm.
- **Face present** → hold the idle inhibit, score the burst.

### Deciding "dozing"
- A burst is **"eyes closed"** if eyes are closed in at least 4 of 5 frames
  (one blink can't do that).
- A burst is **"head down"** if head pitch is well below his normal resting
  pitch (threshold to tune; start around 25° below baseline).
- **Baseline** (*Claude's call*): learn his normal open-eye score and head
  pitch from recent awake bursts (rolling, e.g. median of the last 20
  minutes), so it adapts to where he sits and how the camera is angled
  relative to the work laptop.
- When one burst looks suspicious, switch to a fast follow-up check after
  **5 s** instead of waiting 30 s (*Claude's call*: cuts time to alarm
  without sampling hard all the time).
- **Known hard case:** looking down at notes or a phone lowers the head and
  the eyelids, which looks a lot like dozing. Distinguish by stillness: a
  dozing face barely moves across the burst and between bursts, while
  reading shows eye and small head movement. The builder should test this
  case on purpose; it's the most likely false alarm.
- **Alarm** when 2 suspicious bursts in a row (eyes closed, or head down
  with eyes closed/not visible).

### Stricter after lunch (*Claude's proposal, not yet confirmed by the user*)
- Between 13:00 and 15:00, sample every 15 s instead of 30 s. Configurable;
  can be turned off.

### Alarm
- Full-screen flashing overlay (bright colour flashing, big "WAKE UP!") on the
  Linux display, drawn above other windows (layer-shell overlay).
- Sound: ~2 s lead-in (a soft rising tone, so speakers waking from standby
  don't eat the loud part), then a loud, sudden tone or buzzer, repeating.
- **Dismissal:** the camera sees his eyes open (and head up) for about
  3 s, **or** any click/key on the Linux machine, **or** after 60 s at most
  (*Claude's call*: his hands are on the work laptop, so being visibly awake has to be
  enough to stop it).
- After an alarm, a 2-minute cooldown before it can fire again.
- If the Linux screen is already locked (e.g. he sat down after it locked),
  the overlay can't show; the sound still plays.

### Speaker keep-alive (on by default)
- The speakers are a soundbar. Tested 2026-12-22: even with
  the WirePlumber no-suspend rule it goes to standby after ~10–15 min of
  digital silence, and the power-button long-press trick from other
  manuals did nothing on this model.
- So while he's present, the watcher plays a continuous near-silent signal
  (pink noise around −60 dBFS, amplitude 0.001) to the default output so the
  soundbar never sees pure silence. Stop it when he's away.
- Being tested 2026-12-22 (ffmpeg pink noise at amplitude 0.001 via
  `pw-play`); record here whether it kept the soundbar awake and whether it
  was audible. If it wasn't enough, raise the level gradually until it is.

### Control and visibility
- Runs as a systemd **user** service, started at login.
- Tray icon (StatusNotifierItem; COSMIC supports it) with: status
  (watching / away / paused), **Pause 1 hour**, **Resume**, **Test alarm**,
  **Quit**.
- Tray menu also has **Open dashboard**.

### Metrics (*plain CSV files — the user preferred CSV over SQLite*)
- Every check: time, verdict (away / awake / suspicious), eye and head
  numbers, interval used.
- Every alarm: time, what triggered it (eyes / head), how it was dismissed
  (awake / click / timeout), seconds to wake, photo filename if any.
- Other events: started, paused/resumed, camera errors.
- Stored as CSV in `~/.local/state/wake-up-buddy/`: monthly `checks-YYYY-MM.csv`,
  `alarms.csv`, `events.csv`, so they open in a spreadsheet.

### Dashboard (*form is Claude's call*)
- A local web page served only on `127.0.0.1`, opened from the tray. No
  external scripts or fonts, nothing leaves the machine.
- Shows: today's checks, time at desk, suspicious checks, alarms; a chart of
  alarms by hour of day over the last 30 days (shows whether the after-lunch
  dip is real); a list of alarms with time, trigger, dismissal, time to wake,
  and the photo thumbnail when there is one.
- Settings: photos on/off, photo folder (typed path; created if missing),
  check intervals, after-lunch window on/off, speaker keep-alive on/off
  (The user asked for this toggle). Saved to the config file and
  applied without restart.

### Photos
- Off by default. When on: at the moment an alarm is triggered, save the one
  frame from the triggering burst that looks most asleep (highest
  eye-closed score) as a JPEG named by date and time, in the chosen folder.
  Default folder `~/Pictures/wake-up-buddy`.
- All other frames live only in memory for the burst and are discarded.
- If the folder can't be written, log it and ring the alarm anyway.

## Changes from the desk test (2026-12-22)

Decided with the user during the first desk test:

- **Desktop window instead of a web page.** Clicking the tray icon (or "Open Wake Up Buddy") opens a native window drawn by the app itself (egui), in its own process like the overlay. Same content as the old page: status, today's numbers, alarms by hour, the alarm list with photos, and settings. The window reads the CSV files and config directly; the running watcher picks up a saved config within a few seconds and writes its status to a small file for the window. There is no web server any more, which also removes the DNS-rebinding concern from the review.
- **Three alarm sounds, chosen in settings:**
  - **Cat's Paw**: gentle. Soft paw taps with a light bell, slowly getting louder. Not purring. Soft pastel flash, slower.
  - **Mother**: a voice saying "Wake up, lazy head!", repeated and getting louder. Orange flash.
  - **Nuclear Fallout Warning**: a wailing civil-defence siren, as strong as the original buzzer. Fast red/white flash. *Default (Claude's call: a gentle default might not wake him).*
- **Custom message** on the flash screen (default "WAKE UP!").
- **Sleepy time** replaces the fixed 1–3 pm checks: an on/off switch, a start and finish he sets (may cross midnight) and its own check interval.
- **Glasses fallback ("slump")**: with glasses the closed-eye reading (0.15–0.19) overlaps phone reading, so when the head is at least 10° below normal, the lids aren't clearly open (below 1.15× the cut-off) and the head hardly moves between checks (under 15% of the eye distance) for 3 checks in a row, 15 s apart (both settable in the window; the user's call: "two or three detections in a row"), it rings. One odd check doesn't restart the minute; closed-eye checks with the head down count towards it.
- **Eyes dropped from the head-down rule** (The user, after a glasses test at 13:58 where shut eyes read 0.23, as open): head at least 7° below normal (settable) and still for the set number of checks rings, whatever the eyes read. The eye-closed rule stays for when eyes are readable. Risk: holding still while reading with the head down.
- **Linux keyboard and mouse activity is proof he's awake**, never the reverse (he types on the work laptop). Uses the compositor's ext-idle-notify v2 input-idle signal with a 20 s timeout; it never sees what is typed. This reverses the original "Linux activity is never a trigger" rule only in the direction of fewer alarms. Background sound was considered and rejected: meeting audio says nothing about whether he's awake.
- **Thresholds tuned** from a guided check: normal eyes 0.266, closed 0.153–0.170, reading a phone 0.182–0.242 (head −23°, held just as still as dozing). Cut-off is now 66% of normal (≈0.176), 0.175 before a baseline exists; "clearly shut" is 90% of the cut-off. Stillness alone can't separate phone reading from dozing; eye openness does.

## Left to the builder

- Exact thresholds and the head-pose maths; tune against real footage of
  the user at his desk (with his OK, frames for tuning stay local and are
  deleted after).
- Which idle-inhibit mechanism COSMIC actually honours
  (`org.freedesktop.ScreenSaver.Inhibit`, `systemd-inhibit --what=idle`,
  or a Wayland idle-inhibit surface). Verify the lock really is held off and
  really is released when he leaves.
- Exact face models (see the plan for the starting choice).
- Packaging (the binary + a systemd user unit is enough).

## Camera-angle check results (2026-12-22)

- C920 at 640×480: face found 100 %, but eyes only ~10 px wide; Face Mesh eye
  points didn't change between open and closed (EAR 0.21–0.23 both).
- Fix: capture 1920×1080 and measure eyelids with MediaPipe Iris on a crop of
  each eye. Result facing the work laptop, glasses on: face 45/45 frames; EAR open
  0.265–0.32 (mean ≈ 0.30), closed 0.187–0.202. Head pitch facing the work laptop is
  about −5° to −20°.
- So "closed" = EAR below **0.75 ×** the learned open-eye baseline (≈ 0.225),
  or below 0.235 before a baseline exists.

## Early check to do before building much

Take a few test frames from the C920 while the user is turned toward the work laptop,
with his OK, and confirm the face models find his face and eyes at that angle. If
it can't, the camera needs repositioning before anything else matters.
