#!/usr/bin/env python3
"""Sanity checks for an app image before it goes onto the bootloader drive."""
import hashlib, struct, sys

APP = 0x08007800
APP_END = 0x0803F000      # last two sectors are reserved (settings + bootloader flag page)

img = open(sys.argv[1], "rb").read()
sp, reset = struct.unpack_from("<II", img, 0)
errors = []
if len(img) > APP_END - APP:
    errors.append(f"image too large: {len(img)} > {APP_END - APP}")
if (sp & 0x2FFF8000) != 0x20000000:
    errors.append(f"initial SP {sp:#x} fails bootloader-style RAM check")
if not (reset & 1) or not (APP <= (reset & ~1) < APP + len(img)):
    errors.append(f"reset vector {reset:#x} not a Thumb address inside the image")
print(f"{sys.argv[1]}: {len(img)} bytes, SP={sp:#x}, Reset={reset:#x}, "
      f"sha256={hashlib.sha256(img).hexdigest()[:16]}...")
if errors:
    print("ERROR:\n  " + "\n  ".join(errors))
    sys.exit(1)
print("Image-Checks OK")
