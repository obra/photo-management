"""Make a shoot to cull: a few pictures turned into bursts, brackets and single photos, as a camera would have written them.

    python3 tools/make_shoot.py OUT PICTURE... [--stops 40] [--seed 7] [--long-edge 2400]

Each burst moves the framing a little from frame to frame and spoils some frames on purpose (missed focus, camera shake, wrong exposure),
so there is a right answer to find; OUT/truth.csv says what was done to every frame. Files are JPEGs with the Exif a culler looks at:
capture time with fractions, camera, serial number, exposure bias, file numbers in order. Needs Pillow and numpy. Never use it on
pictures you may not share: the results are for tests, demonstrations and screenshots.
"""
import argparse
import csv
import datetime as dt
import io
import pathlib
import random
import struct

import numpy as np
from PIL import Image, ImageFilter


def exif(when, make, model, serial, bias_thirds, iso):
    """An APP1 segment with the handful of tags a culler reads (little-endian TIFF, IFD0 and the Exif IFD)."""
    stamp = when.strftime("%Y:%m:%d %H:%M:%S").encode() + b"\0"
    sub = f"{when.microsecond // 10000:02d}".encode() + b"\0"
    ifd0 = [(0x010F, 2, make.encode() + b"\0"), (0x0110, 2, model.encode() + b"\0"), (0x0112, 3, struct.pack("<H", 1)), (0x8769, 4, None)]
    sub_ifd = [
        (0x829A, 5, struct.pack("<II", 1, 500)),
        (0x829D, 5, struct.pack("<II", 28, 10)),
        (0x8827, 3, struct.pack("<H", iso)),
        (0x9003, 2, stamp),
        (0x9004, 2, stamp),
        (0x9204, 10, struct.pack("<ii", bias_thirds, 3)),
        (0x920A, 5, struct.pack("<II", 85, 1)),
        (0x9291, 2, sub),
        (0xA431, 2, serial.encode() + b"\0"),
    ]
    size = {1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 10: 8}

    def block(entries, start, pointer=None):
        out, extra, at = struct.pack("<H", len(entries)), b"", start + 2 + 12 * len(entries) + 4
        for tag, kind, data in entries:
            data = struct.pack("<I", pointer) if data is None else data
            count = len(data) // size[kind]
            if len(data) <= 4:
                value = data.ljust(4, b"\0")
            else:
                value = struct.pack("<I", at + len(extra))
                extra += data + b"\0" * (len(data) % 2)
            out += struct.pack("<HHI", tag, kind, count) + value
        return out + struct.pack("<I", 0) + extra

    first = block(ifd0, 8, 0)
    tiff = b"II*\0" + struct.pack("<I", 8) + block(ifd0, 8, 8 + len(first)) + block(sub_ifd, 8 + len(first))
    body = b"Exif\0\0" + tiff
    return b"\xff\xe1" + struct.pack(">H", len(body) + 2) + body


def shake(img, length, angle):
    """Blur along a line, as a hand that moved during the exposure."""
    n = max(3, int(length) | 1)
    kernel = np.zeros((n, n))
    for t in np.linspace(-0.5, 0.5, 4 * n):
        kernel[int(round((n - 1) * (0.5 + t * np.sin(angle)))), int(round((n - 1) * (0.5 + t * np.cos(angle))))] = 1
    kernel /= kernel.sum()
    a = np.asarray(img, dtype=np.float32)
    out = sum(np.roll(a, (y - n // 2, x - n // 2), (0, 1)) * k for (y, x), k in np.ndenumerate(kernel) if k)
    return Image.fromarray(np.clip(out, 0, 255).astype(np.uint8))


def frame(src, rng, noise, edge, look):
    """One exposure of `src`: `look` is dict(dx, dy, blur, shake, angle, ev, zoom)."""
    w, h = src.size
    keep = 0.86 / look["zoom"]
    cw, ch = w * keep, h * keep
    x = (w - cw) * (0.5 + look["dx"])
    y = (h - ch) * (0.5 + look["dy"])
    scale = edge / max(cw, ch)
    img = src.resize((round(cw * scale), round(ch * scale)), Image.Resampling.LANCZOS, box=(x, y, x + cw, y + ch))
    if look["blur"] > 0:
        img = img.filter(ImageFilter.GaussianBlur(look["blur"] * edge / 2400))
    if look["shake"] > 0:
        img = shake(img, look["shake"] * edge / 2400, look["angle"])
    a = np.asarray(img, dtype=np.float32) * 2.0 ** (look["ev"] / 2.2)
    a += noise.normal(0, 3.0, a.shape[:2])[..., None]
    return Image.fromarray(np.clip(a, 0, 255).astype(np.uint8))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", type=pathlib.Path)
    ap.add_argument("pictures", nargs="+", type=pathlib.Path)
    ap.add_argument("--stops", type=int, default=40)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--long-edge", type=int, default=2400)
    o = ap.parse_args()
    rng, noise = random.Random(o.seed), np.random.default_rng(o.seed)
    pictures = [Image.open(p).convert("RGB") for p in o.pictures]
    folder = o.out / "DCIM" / "100TEST"
    folder.mkdir(parents=True, exist_ok=True)
    bodies = [["TESTCO", "TESTCO X1", "3001207", 412], ["TESTCO", "TESTCO X1", "3004455", 9988]]
    when, rows = dt.datetime(2026, 6, 14, 14, 2, 10), []
    for stop in range(o.stops):
        src = pictures[(stop * 7 + rng.randrange(len(pictures))) % len(pictures)]
        kind = rng.choices(["burst", "single", "bracket"], [6, 3, 1])[0]
        body = bodies[0 if rng.random() < 0.8 else 1]
        count = {"burst": rng.choice([3, 4, 6, 6, 9, 12, 17]), "single": 1, "bracket": 3}[kind]
        # framed a little high, where faces are
        aim, zoom, best = (rng.uniform(-0.25, 0.25), rng.uniform(-0.45, -0.2)), rng.uniform(1.0, 1.25), rng.randrange(count)
        tied = kind == "burst" and rng.random() < 0.2
        for i in range(count):
            look = dict(dx=aim[0] + rng.uniform(-0.05, 0.05), dy=aim[1] + rng.uniform(-0.05, 0.05), zoom=zoom, blur=0.0, shake=0.0, angle=0.0, ev=0.0)
            if kind == "bracket":
                look["ev"] = (0, -2, 2)[i]
            elif kind == "burst" and not tied and i != best:
                spoil = rng.choices(["soft", "shake", "dark", "bright", "slight"], [4, 3, 1, 1, 3])[0]
                look["blur"] = {"soft": rng.uniform(4, 9), "slight": rng.uniform(1.6, 2.6)}.get(spoil, 0.0)
                look["shake"] = rng.uniform(12, 26) if spoil == "shake" else 0.0
                look["angle"] = rng.uniform(0, np.pi)
                look["ev"] = {"dark": -2.2, "bright": 1.8}.get(spoil, 0.0)
            name = f"DSC_{body[3]:04d}.JPG"
            body[3] = body[3] % 9999 + 1
            data = io.BytesIO()
            frame(src, rng, noise, o.long_edge, look).save(data, "JPEG", quality=90)
            bias = {0: 0, -2: -6, 2: 6}[int(look["ev"])] if kind == "bracket" else 0
            jpeg = data.getvalue()
            (folder / name).write_bytes(jpeg[:2] + exif(when, body[0], body[1], body[2], bias, 400) + jpeg[2:])
            rows.append([name, stop + 1, i + 1, count, kind, "best" if i == best and kind == "burst" and not tied else "", "tied" if tied else "",
                         round(look["blur"], 1), round(look["shake"], 1), look["ev"]])
            when += dt.timedelta(milliseconds=rng.choice([90, 110, 130, 180]) if kind != "single" else 0)
        when += dt.timedelta(seconds=rng.choice([6, 9, 20, 45, 140]))
    with open(o.out / "truth.csv", "w", newline="") as f:
        csv.writer(f).writerows([["file", "stop", "frame", "of", "kind", "best", "tied", "soft", "shake", "ev"], *rows])
    print(f"{len(rows)} photos in {o.stops} stops: {folder}")


if __name__ == "__main__":
    main()
