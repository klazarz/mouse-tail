# Mouse Tail for macOS

Mouse Tail is a Rust menu bar app that draws a fading trail behind the pointer. The overlay lets clicks and drags reach the app underneath.

## Build and open

On a Mac with Rust, Cargo, and the Xcode Command Line Tools installed, run these commands from the repository root:

```sh
./macos/build.sh
open "macos/dist/Mouse Tail.app"
```

You can also open **Mouse Tail.app** from Finder. Move the pointer across a window to see the trail. Use the Mouse Tail menu bar item to pause, resume, or quit. Quit the running copy before opening a rebuild.

Open **Presets** to switch between **Basic** (black in light mode, white in dark mode), **Spark** (a thin crimson or gold trail), and **Aurora** (cycling coral, teal, and yellow). **Custom** recalls your manually selected settings. Editing a preset saves the result under **Custom**. Aurora keeps cycling when you change width, opacity, or fade. Picking a color switches the trail to that solid color. The selected preset is remembered between launches.

Use **Trail Color…** to open the macOS color picker. **Width**, **Opacity**, and **Fade Duration** offer preset values. Changes apply immediately and are saved for the next launch.

On macOS 13 or later, select **Start at Login** to launch Mouse Tail when you sign in. The checkmark reflects the macOS Login Items setting.

Mouse Tail samples at 20 ms while tracking movement. Once the trail disappears, it waits for mouse movement with a slower fallback check. **Pause** stops the tracking timer and removes the movement monitors.

## Try it

- Click text, select it by dragging, and switch between apps with the trail running.
- Move the pointer across displays, including displays with different scaling.
- Switch Spaces and enter a full-screen app to check where the overlay appears.
- Pause the trail, move the pointer, and resume it from the menu bar.

The build script creates an app for the Mac's native architecture and signs it locally for testing. Public distribution would also require a release signing and notarization workflow.
