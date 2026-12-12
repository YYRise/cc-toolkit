"""Record docs/images/demo-{en,zh}.gif: run cck in a pseudo-terminal on made-up
sessions, press the keys in STORY, draw each screen and join them into a GIF.

Needs macOS (for Menlo and PingFang), ffmpeg, and pyte and Pillow:

    python3 -m venv /tmp/cck-demo-venv && /tmp/cck-demo-venv/bin/pip install pyte Pillow
    cargo build
    python3 -I scripts/demo/gen_demo.py en /tmp/cck-demo-en
    /tmp/cck-demo-venv/bin/python -I scripts/demo/record.py en target/debug/cck \
        /tmp/cck-demo-en docs/images/demo-en.gif

and the same for zh. Two `sleep` processes stand in for running Claude Code sessions,
registered the way Claude Code does it. The screens are saved with the frames (as JSON, so
reading them back runs no code), so after a change to the drawing
`record.py render FRAMES_DIR OUT.gif` draws them again.
"""
import fcntl
import glob
import json
import os
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

import pyte
from wcwidth import wcwidth
from PIL import Image, ImageDraw, ImageFont

# 140x22 cells of Menlo 13px, 17.5px apart, in a 1120x448 image with the free space at
# the bottom: the size the README's GIFs have always had.
COLS, ROWS = 140, 22
W, H = 1120, 448
FONT_SIZE = 13
CJK_SIZE = 15  # Chinese fills its two cells, as in a terminal
CELL_W = 0.6015625 * FONT_SIZE  # Menlo's advance
CELL_H = 17.5
PAD_X, PAD_Y = 12, 12
BASELINE = 13.3
WEIGHT = 0.5  # glyph coverage exponent: below 1 draws heavier strokes, as terminals do

BG = (28, 28, 28)
FG = (214, 214, 214)
# The 16 base colors, softer than xterm's (keyed by pyte's hex for them).
BASE16 = {
    "000000": (40, 40, 40), "cd0000": (224, 85, 85), "00cd00": (78, 201, 92),
    "cdcd00": (214, 190, 80), "0000ee": (90, 130, 230), "cd00cd": (200, 110, 200),
    "00cdcd": (80, 190, 210), "e5e5e5": (214, 214, 214), "7f7f7f": (120, 120, 120),
    "ff0000": (240, 110, 110), "00ff00": (110, 230, 120), "ffff00": (240, 220, 110),
    "5c5cff": (120, 160, 255), "ff00ff": (230, 130, 230), "00ffff": (110, 220, 240),
    "ffffff": (255, 255, 255),
}
NAMED = {
    "black": "000000", "red": "cd0000", "green": "00cd00", "brown": "cdcd00",
    "yellow": "cdcd00", "blue": "0000ee", "magenta": "cd00cd", "cyan": "00cdcd",
    "white": "e5e5e5", "brightblack": "7f7f7f", "brightred": "ff0000",
    "brightgreen": "00ff00", "brightbrown": "ffff00", "brightyellow": "ffff00",
    "brightblue": "5c5cff", "brightmagenta": "ff00ff", "brightcyan": "00ffff",
    "brightwhite": "ffffff",
}

MENLO = "/System/Library/Fonts/Menlo.ttc"
# PingFang SC Regular and Semibold; macOS keeps PingFang among its downloaded assets.
CJK = [(p, 3, 11) for p in sorted(glob.glob(
    "/System/Library/AssetsV2/com_apple_MobileAsset_Font*/*.asset/AssetData/PingFang.ttc"))]
CJK.append(("/System/Library/Fonts/Hiragino Sans GB.ttc", 0, 2))  # W3 and W6
SYMBOLS = "/System/Library/Fonts/Apple Symbols.ttf"

DOWN, CTRL_T, CTRL_S, CTRL_U, ESC = "\x1b[B", "\x14", "\x13", "\x15", "\x1b"
S_DOWN, S_UP, TAB = "\x1b[1;2B", "\x1b[1;2A", "\t"

# (keys, seconds the resulting frame stays up; None: no frame)
# One Down: the cursor starts on the first session, and a second Down would stop on a
# project header, which cannot be selected and keeps the previous preview.
# Then a range: Shift-Down twice from there (the header is skipped), Shift-Up once takes
# the last row off; back to the first row and Tab clear it unseen before the search.
RANGE = [(S_DOWN, 0.7), (S_DOWN, 1.2), (S_UP, 1.4), (S_UP, None), (TAB, None)]
STORY = {
    "en": [
        ("", 2.0), (DOWN, 1.6), *RANGE,
        ("d", 0.2), ("a", 0.2), ("r", 0.2), ("k", 2.2),
        (CTRL_U, None), (CTRL_T, 1.0),
        ("r", 0.2), ("e", 0.2), ("p", 0.2), ("l", 0.2), ("a", 0.2), ("y", 3.2),
        (CTRL_U, None), (CTRL_T, None), (CTRL_S, 2.56),
    ],
    "zh": [
        ("", 2.0), (DOWN, 1.6), *RANGE,
        ("暗", 0.36), ("色", 2.36),
        (CTRL_U, None), (CTRL_T, 1.0),
        ("第", 0.32), ("一", 0.36), ("次", 3.36),
        (CTRL_U, None), (CTRL_T, None), (CTRL_S, 2.52),
    ],
}

RUNNING = ["6513270e-269e-4d37-b2a7-4de452e6b438", "6b0d549b-8f2c-4d6e-a1b3-c5d7e9f1a3b5"]


class Screen(pyte.Screen):
    """Answers the terminal queries (cursor position, device attributes) and keeps
    faint text, which pyte drops: skim draws its info line and the rows that cannot be
    selected faint. It rides in the blink attribute, which nothing here uses."""

    def __init__(self, cols, rows, fd):
        super().__init__(cols, rows)
        self.fd = fd

    def report_device_status(self, mode, **kwargs):
        # tmux asks private status reports (CSI ? 996 n); answer only the plain ones.
        if kwargs.get("private"):
            return
        return super().report_device_status(mode)

    def write_process_input(self, data):
        os.write(self.fd, data.encode())

    def select_graphic_rendition(self, *attrs, **kwargs):
        if not attrs:  # CSI m resets everything
            return super().select_graphic_rendition(**kwargs)
        out, i = [], 0
        while i < len(attrs):
            if attrs[i] in (38, 48) and i + 1 < len(attrs):
                # 38;5;N and 38;2;R;G;B: the numbers after are colors, not attributes.
                n = {5: 3, 2: 5}.get(attrs[i + 1], 2)
                out += attrs[i:i + n]
                i += n
                continue
            # Faint on (2) sets blink; normal intensity (22) ends bold and faint.
            out += {2: [5], 22: [22, 25], 5: [], 25: []}.get(attrs[i], [attrs[i]])
            i += 1
        if out:
            super().select_graphic_rendition(*out, **kwargs)


class Term:
    ALT = (b"\x1b[?1049h", b"\x1b[?1049l")

    def __init__(self, argv, env, cwd):
        self.master, slave = os.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        self.screen = Screen(COLS, ROWS, self.master)
        self.stream = pyte.ByteStream(self.screen)
        self.lock = threading.Lock()
        self.last = time.monotonic()
        self.carry = b""
        self.proc = subprocess.Popen(argv, stdin=slave, stdout=slave, stderr=slave, env=env,
                                     cwd=cwd, start_new_session=True)
        os.close(slave)
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        while True:
            try:
                data = os.read(self.master, 65536)
            except OSError:
                return
            if not data:
                return
            with self.lock:
                self._feed(self.carry + data)
                self.last = time.monotonic()

    def _feed(self, data):
        # A real terminal clears the alternate screen when an app enters it; pyte has
        # no alternate screen, so clear it here. Keep a possibly cut sequence for later.
        self.carry = b""
        for i in range(1, 8):
            if any(seq.startswith(data[-i:]) for seq in self.ALT) and data[-i:] not in self.ALT:
                self.carry, data = data[-i:], data[:-i]
                break
        while True:
            hits = [(data.find(seq), seq) for seq in self.ALT if seq in data]
            if not hits:
                break
            pos, seq = min(hits)
            self.stream.feed(data[:pos])
            self.screen.reset()
            data = data[pos + len(seq):]
        self.stream.feed(data)

    def send(self, keys):
        if keys:
            os.write(self.master, keys.encode())

    def settle(self, quiet=0.4, least=0.3, most=6.0):
        start = time.monotonic()
        while True:
            time.sleep(0.05)
            now = time.monotonic()
            with self.lock:
                idle = now - self.last
            if (now - start >= least and idle >= quiet) or now - start >= most:
                return

    def snapshot(self):
        with self.lock:
            buf = self.screen.buffer
            return [[(c.data, c.fg, c.bg, c.bold, c.reverse, c.blink) for c in
                     (buf[y][x] for x in range(COLS))] for y in range(ROWS)]


def rgb(color, default):
    if color == "default":
        return default
    color = NAMED.get(color, color)
    if color in BASE16:
        return BASE16[color]
    try:
        return tuple(int(color[i:i + 2], 16) for i in (0, 2, 4))
    except ValueError:
        return default


class Fonts:
    def __init__(self):
        cjk, regular, bold = CJK[0]
        self.regular = [ImageFont.truetype(MENLO, FONT_SIZE, index=0),
                        ImageFont.truetype(cjk, CJK_SIZE, index=regular),
                        ImageFont.truetype(SYMBOLS, FONT_SIZE)]
        self.bold = [ImageFont.truetype(MENLO, FONT_SIZE, index=1),
                     ImageFont.truetype(cjk, CJK_SIZE, index=bold),
                     ImageFont.truetype(SYMBOLS, FONT_SIZE)]
        self.cache = {}

    @staticmethod
    def _shape(font, ch):
        im = Image.new("L", (40, 40), 0)
        ImageDraw.Draw(im).text((8, 8), ch, font=font, fill=255)
        return im.tobytes()

    def pick(self, ch, bold):
        key = (ch, bold)
        if key not in self.cache:
            chain = self.bold if bold else self.regular
            self.cache[key] = chain[-1]
            for font in chain:
                # A missing glyph draws the font's .notdef box, the same as for a
                # private-use code point no font has.
                if self._shape(font, ch) != self._shape(font, "\U000F0001"):
                    self.cache[key] = font
                    break
        return self.cache[key]


def draw_box(d, ch, x0, x1, top, color):
    cx = round((x0 + x1) / 2)
    mid = round(top + CELL_H / 2)
    left, right, bottom = round(x0), round(x1), round(top + CELL_H)
    if ch == "─":
        d.line([(left, mid), (right, mid)], fill=color)
    elif ch == "│":
        d.line([(cx, top), (cx, bottom)], fill=color)
    elif ch == "╭":
        r = 3
        d.line([(cx + r, mid), (right, mid)], fill=color)
        d.line([(cx, mid + r), (cx, bottom)], fill=color)
        d.arc([cx, mid, cx + 2 * r, mid + 2 * r], 180, 270, fill=color)
    else:
        return False
    return True


def render(frame, fonts):
    img = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(img)
    cells = []
    for y, row in enumerate(frame):
        top = PAD_Y + y * CELL_H
        x = 0
        while x < COLS:
            ch, fg, bg, bold, rev, faint = row[x]
            # pyte keeps the halves of a wide char that a narrow one half overwrote; a
            # terminal blanks the rest, so draw a wide char only while it is whole.
            # (One in the last column, where skim's preview wrapping sometimes puts one,
            # spills into the margin.)
            span = 1
            if wcwidth(ch) == 2:
                if x + 1 == COLS or row[x + 1][0] == "":
                    span = 2
                else:
                    ch = " "
            fgc, bgc = rgb(fg, FG), rgb(bg, BG)
            if rev:
                fgc, bgc = bgc, fgc
            if faint:  # half way to the background, as terminals draw it
                fgc = tuple((f + b) // 2 for f, b in zip(fgc, bgc))
            x0, x1 = PAD_X + x * CELL_W, PAD_X + (x + span) * CELL_W
            if bgc != BG:
                d.rectangle([round(x0), round(top), round(x1) - 1, round(top + CELL_H) - 1],
                            fill=bgc)
            cells.append((ch, x0, x1, top, fgc, bold))
            x += span
    # Glyphs go into a coverage mask first, so their strokes can be made a little
    # heavier (WEIGHT) before they are painted in their cells' colors.
    cover = Image.new("L", (W, H), 0)
    dc = ImageDraw.Draw(cover)
    paint = Image.new("RGB", (W, H), FG)
    dp = ImageDraw.Draw(paint)
    for ch, x0, x1, top, fgc, bold in cells:
        if not ch.strip() or draw_box(d, ch, x0, x1, top, fgc):
            continue
        font = fonts.pick(ch, bold)
        w = font.getlength(ch)
        dc.text((x0 + (x1 - x0 - w) / 2, top + BASELINE), ch, font=font, fill=255, anchor="ls")
        dp.rectangle([round(x0), round(top), round(x1) - 1, round(top + CELL_H) - 1], fill=fgc)
    cover = cover.point([round(255 * (v / 255) ** WEIGHT) for v in range(256)])
    return Image.composite(paint, img, cover)


def main():
    lang, out = sys.argv[1], sys.argv[4]
    cck, home = os.path.abspath(sys.argv[2]), os.path.abspath(sys.argv[3])  # cck runs in home
    sleepers = [subprocess.Popen(["sleep", "600"]) for _ in RUNNING]
    try:
        for p, sid in zip(sleepers, RUNNING):
            with open(os.path.join(home, ".claude", "sessions", f"{p.pid}.json"), "w") as f:
                json.dump({"pid": p.pid, "sessionId": sid}, f)
        env = {"HOME": home, "PATH": "/usr/bin:/bin", "TERM": "xterm-256color",
               "LANG": "zh_CN.UTF-8" if lang == "zh" else "en_US.UTF-8", "CCK_LANG": lang}
        term = Term([cck, "s", "-a"], env, home)
        term.settle(quiet=0.8, least=1.0)
        frames = []
        for keys, hold in STORY[lang]:
            term.send(keys)
            term.settle()
            if hold is not None:
                frames.append((term.snapshot(), hold))
        term.send(ESC)
        try:
            term.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            term.proc.kill()
    finally:
        for p in sleepers:
            p.kill()
        for p in sleepers:
            try:
                os.remove(os.path.join(home, ".claude", "sessions", f"{p.pid}.json"))
            except FileNotFoundError:
                pass

    tmp = tempfile.mkdtemp(prefix="cck-demo-frames-")
    with open(os.path.join(tmp, "frames.json"), "w") as f:
        json.dump(frames, f)
    make_gif(frames, tmp, out)


def concat_quote(path):
    """A path quoted for ffmpeg's concat list, which ends a quote at any '."""
    return "'" + path.replace("'", "'\\''") + "'"


def make_gif(frames, tmp, out):
    fonts = Fonts()
    lines = []
    for i, (frame, hold) in enumerate(frames):
        name = os.path.join(tmp, f"f{i:03}.png")
        render(frame, fonts).save(name)
        lines += [f"file {concat_quote(name)}", f"duration {hold}"]
    # The concat demuxer drops the last duration otherwise.
    lines.append(f"file {concat_quote(name)}")
    listing = os.path.join(tmp, "list.txt")
    with open(listing, "w") as f:
        f.write("\n".join(lines) + "\n")
    subprocess.run(["ffmpeg", "-y", "-v", "error", "-f", "concat", "-safe", "0", "-i", listing,
                    "-vf", "split[a][b];[a]palettegen=max_colors=256:stats_mode=full[p];"
                           "[b][p]paletteuse=dither=none",
                    "-fps_mode", "vfr", "-loop", "0", out], check=True)
    print(out, len(frames), "frames, frames kept in", tmp)


if __name__ == "__main__":
    if sys.argv[1] == "render":  # record.py render FRAMES_DIR OUT.gif
        with open(os.path.join(sys.argv[2], "frames.json")) as f:
            make_gif(json.load(f), sys.argv[2], sys.argv[3])
    else:
        main()
