#!/usr/bin/env python3
"""Otimiza imagens estáticas e GIFs/APNGs do acervo para WebP (slides 1280px, alternativas 640px).
Vídeos .mp4 e .webm são preservados intactos (sem transcodificação).
"""
import argparse
import shutil
import subprocess
import sys
from pathlib import Path


def convert_with_pillow(src: Path, dst: Path, max_width: int) -> None:
    from PIL import Image, ImageSequence

    with Image.open(src) as img:
        is_animated = getattr(img, "is_animated", False) and getattr(img, "n_frames", 1) > 1
        if is_animated:
            frames = []
            durations = []
            for frame in ImageSequence.Iterator(img):
                fr = frame.convert("RGBA")
                if fr.width > max_width:
                    h = max(1, int(fr.height * (max_width / fr.width)))
                    fr = fr.resize((max_width, h), Image.Resampling.LANCZOS)
                frames.append(fr)
                durations.append(frame.info.get("duration", 100))
            frames[0].save(
                dst,
                format="WEBP",
                save_all=True,
                append_images=frames[1:],
                duration=durations,
                loop=0,
                quality=82,
            )
        else:
            conv = img.convert("RGBA") if img.mode in ("P", "LA", "RGBA") else img.convert("RGB")
            if conv.width > max_width:
                h = max(1, int(conv.height * (max_width / conv.width)))
                conv = conv.resize((max_width, h), Image.Resampling.LANCZOS)
            conv.save(dst, format="WEBP", quality=84, method=6)


def main() -> int:
    parser = argparse.ArgumentParser(description="Otimização em lote de mídias para WebP (Quati)")
    parser.add_argument("acervo_dir", type=Path, help="Diretório do acervo (ex: ./acervo)")
    parser.add_argument("--modo", choices=["slide", "alternativa"], default="slide")
    args = parser.parse_args()

    max_width = 1280 if args.modo == "slide" else 640
    exts = {".png", ".jpg", ".jpeg", ".gif", ".apng", ".bmp"}

    if not args.acervo_dir.exists():
        print(f"Diretório não encontrado: {args.acervo_dir}", file=sys.stderr)
        return 1

    converted = 0
    for path in sorted(args.acervo_dir.rglob("*")):
        if not path.is_file():
            continue
        ext = path.suffix.lower()
        if ext in (".mp4", ".webm", ".webp", ".svg"):
            continue
        if ext not in exts:
            continue

        dst = path.with_suffix(".webp")
        if ext == ".gif" and shutil.which("gif2webp"):
            subprocess.run(["gif2webp", "-q", "82", str(path), "-o", str(dst)], check=True)
        else:
            convert_with_pillow(path, dst, max_width)
        converted += 1
        print(f"OK: {path} -> {dst} (max_width={max_width}px)")

    print(f"Total convertido: {converted}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
