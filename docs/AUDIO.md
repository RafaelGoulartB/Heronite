# Audio channels and replays

## Switch outputs before starting a game

In console mode, turn on [**Customize → Interface → Audio output button**](../assets/screenshots/console-audio-settings.png). It’s off by default. Your choice applies across themes on this computer, even when status icons are hidden.

On the game library screen, press **Select** (View on Xbox) or **Tab**, or click the speaker in the top bar. A check mark shows the system's current output. Choose a device and press **A** or **Enter** to make it the system default. Press **X** to refresh after connecting a device, or **B** or **Esc** to cancel.

![The TV is the current audio output and Bluetooth headphones are highlighted in the console library](../assets/screenshots/console-audio-output.png)

## Set up the overlay

Open **Settings → Overlay → Audio**. By default, System follows the default output and Game follows the game's audio streams. Leave these choices in place to keep automatic detection.

To use virtual outputs, first route the game, voice chat and music to their respective outputs in your system or audio manager. Then choose an existing output for Game. Use **Add channel** to add Chat, Media or a microphone. You can rename and reorder up to eight channels. Under **Show playing apps**, turn off the apps you want to hide. The overlay gives your assigned channels priority over apps.

![Game, Chat, Media and a microphone assigned to existing devices](../assets/screenshots/audio-mixer.webp)

In the overlay's **Audio** tab, use left and right to set the selected channel's volume and A to mute or unmute it. Adjusting microphone gain keeps a muted mic muted. Changing the default output with Y is a separate action. If an assigned device is unavailable, reconnect it and reopen Audio or refresh the settings.

## Record two tracks on Linux

Heronite uses GPU Screen Recorder and `pactl` with PulseAudio or PipeWire’s PulseAudio server. To record a mix for listening and a second track for editing, open **Settings → Replay**.

1. Enable replay and set **Sound** to **Custom**. The first time you do this, Heronite creates an empty **Track 1**.
2. In **Track 1**, use **Add source** to select the game output, then repeat for the chat output and your microphone. Use the pencil to name the track *Game + Voice*.
3. Choose **Add track**, select the same game output and name the new track *Game*. Leave Media out of both tracks.

The source picker shows the channel names you assigned in the mixer alongside the device names. Each track needs at least one source. If you have an empty track, add a source or remove that track to start recording.

| Track | Sources | Use |
| --- | --- | --- |
| Game + Voice | Game, Chat, microphone | Listen to the full conversation in the console player |
| Game | Game | Edit gameplay with the voices left out |

![A replay with two tracks sharing the same game output](../assets/screenshots/replay-audio.webp)

A track captures everything sent to its selected outputs. In this example, music stays out of both tracks as long as it plays only on Media. Hiding an app in the overlay only changes which sliders appear. Renaming or reassigning a mixer channel leaves the recording sources unchanged.

Press **Guide + X** to save a replay. If a selected source disappears, Heronite discards the current replay buffer and starts a fresh one once every selected source is available. Changing the mix also starts a fresh buffer. Renaming a track keeps the buffer. FFmpeg writes custom track names to the saved MP4 when available.

## Watch from the controller

Open the game’s **Captures** tab in console mode. Use **Filter** to switch between all captures, screenshots and replays. Select a clip with A, press A again to pause or resume, and press B to return to the gallery. The built-in player uses FFmpeg and plays the first audio track. Open the file in a player or editor with track selection to use the others.

![Screenshots and replays together on the console game page](../assets/screenshots/console-captures.webp)
