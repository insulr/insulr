# Demos

`<AppDemo>` shows a capture of Insulr's window in a page of the docs. The capture is an SVG, so it stays sharp at any size. Pointing at a button shows the app's tooltip for it, and a demo can outline buttons that lead to other captures. The button under the window's right corner enlarges it.

## A frame

A frame is one capture. This is `tabs`:

```md
<AppDemo frame="tabs" />
```

<AppDemo frame="tabs" />

`crop` shows part of a frame, as `x y width height` in the frame's own pixels. A frame is 1280 by 800 and the text column 688 pixels wide, so a whole frame shows at about half size. A crop up to 688 pixels wide shows at full size or larger.

```md
<AppDemo frame="tabs" crop="880 0 400 160">
The tab sidebar, with one tab under another.
</AppDemo>
```

<AppDemo frame="tabs" crop="880 0 400 160">
The tab sidebar, with one tab under another.
</AppDemo>

The text between the tags is the caption. `alt` sets the image's text for screen readers, which is otherwise "Insulr's window".

## A demo with steps

A demo is a file in `docs/demos`, named for what goes in `name`. Each step shows a frame, and its links say which buttons lead to which other steps. This is `demos/tabs.json`:

```md
<AppDemo name="tabs" />
```

<AppDemo name="tabs" />

<<< @/demos/tabs.json

A step has these fields. Only `frame` is needed.

| Field | What it is |
|---|---|
| `frame` | the frame to show |
| `id` | what links call this step, when two steps show the same frame. It's the frame's name otherwise |
| `label` | the step's name on its button under the window |
| `title`, `hint` | the caption. `hint` is HTML, so it can have `<kbd>` and `<code>` |
| `crop` | the part of the frame to show, as `[x, y, width, height]` |
| `links` | the buttons that lead to other steps |
| `keys` | keys that lead to other steps while the demo has the focus, such as `{ "shift+f9": "tabs" }`. Modifiers come first, in the order `ctrl`, `alt`, `shift` |
| `back` | the step that <kbd>Escape</kbd> or a click outside every link goes to, for a frame showing a dialog or an overlay |

A link has `to`, the step it leads to, and one of two ways to say where it is. `tooltip` is the tooltip of a widget in the frame, and a `*` at its end matches any tooltip starting with the text before it. When several widgets have that tooltip they all become links, unless `nth` picks one, counting from 1. `rect` is `[x, y, width, height]` for something with no tooltip, and `label` is what hovering over it shows.

The build fails when a link, key, or `back` names a step the demo doesn't have, and when a page names a demo or a frame that has no file.

## Where frames come from

A frame is two files in `docs/public/frames`: `NAME.svg`, and `NAME.json` with the frame's size and the place and text of each tooltip. `scripts/screencast/frames.sh` makes them all again from the app in this checkout:

```sh
scripts/screencast/frames.sh           # build, capture, and write the frames
scripts/screencast/frames.sh --reuse   # write the frames from the last capture
```

It runs the app in [the screencast's](#the-screencast) sandbox, with the settings and workspaces from `scripts/screencast/frames/home`. `frames.py` plays the story the demos tell, mostly with `insulr` commands, and types into Go To. For each frame the app saves GTK's render nodes for its window, and each tooltip with its place, and `node2svg.py` turns the nodes into the SVG. Each run is kept in `target/screencast/runs`, and `target/screencast/frames` links to the last one's captures. It needs the programs the screencast needs, except ffmpeg and playwright.

The build doesn't check a link's `tooltip` against its frame. A link whose tooltip has changed is left out without an error, so compare the demos' `tooltip` links with the new JSON files after capturing the frames again.

## The screencast

The README and the home page show a recording of a scene in Insulr's window: the README as `public/screencast.svg`, from insulr.dev, and the home page as videos made from the SVG, one for each theme. The scene is in `scripts/screencast/scene.py`. `scripts/screencast/run.sh` records it again, and makes the pictures in `public/screenshots`, which software centers show, from three of its frames:

```sh
scripts/screencast/run.sh           # build, record, and write the SVG
scripts/screencast/run.sh --reuse   # write the SVG from the last recording
scripts/screencast/run.sh --video   # write the videos from the SVG as well
```

The script builds the app with the `capture` feature into `target/screencast`. It runs it on mutter's headless desktop, in a bwrap sandbox with a network of its own, a home at `/home/dev`, and the recipe-box project, all from `scripts/screencast`. The `ssh`, `pnpm`, and other commands in `scripts/screencast/bin` print what the real ones would. `agent` there is made up: it does what a coding agent does, a step each time `scene.py` tells it to go on.

`scene.py` presses keys and clicks through the desktop's interface for remote control. At each step the app saves GTK's render nodes for its window, or each frame of it as panes move. To draw enough of those, the app moves its panes at a quarter of their speed, and the recording plays them four times as fast. `animate.py` turns the nodes into one SVG that cuts from one to the next at the times `scene.py` gives, with the pointer, and the keys under the window as they're pressed.

The arc that turns in the mark of an agent at work is at another angle in each shot. The app names those marks in its render nodes, with the `capture` feature, and `animate.py` draws the arc itself and turns it.

`animate.py` draws each element of the window once, and shows it while the shots that have it show. A browser shows none of an SVG until it has read it all, and one that draws every shot whole takes Chromium and Firefox about five seconds to read, against a third of a second for this one.

With `--video`, `video.py` plays that SVG in headless Chromium a frame at a time, at 60 frames a second and twice the SVG's size. ffmpeg encodes the frames over each theme's page color, as `public/screencast-light.mp4` and `public/screencast-dark.mp4`, and the first frame of each is saved as a `.webp` of the same name. On the home page, `<Screencast>` plays the video for the page's theme, and shows its first frame until it plays.

It needs bwrap, mutter, git, jq, Chromium, Firefox, waypipe, GNOME's text editor, rsvg-convert, and Python with PyGObject, fontTools, and Pillow. `--video` also needs ffmpeg with libx264, and Python's playwright. Each run keeps its frames in `target/screencast/runs`, and `target/screencast/recording` links to the last run's.

The SVG and the videos [aren't in git](./docs#recordings). Without the videos the home page shows the first frame. They can be made from the SVG, without a recording:

```sh
python3 scripts/screencast/video.py docs/public/screencast.svg docs/public/screencast
```
