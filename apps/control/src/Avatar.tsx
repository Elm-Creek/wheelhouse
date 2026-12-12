import { useEffect, useState } from "react";
import { get } from "../../shared/api";
import type { Machine } from "../../shared/types";

// Pictures by the name the daemon gives each one; a changed picture has a new name.
const cache = new Map<string, string>();

function usePicture(m: Pick<Machine, "id" | "picture">): string {
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!m.picture || cache.has(m.picture)) return;
    let live = true;
    get<{ image: string }>(`/v1/machines/${m.id}/picture`)
      .then((r) => {
        cache.set(m.picture, r.image);
        if (live) redraw((n) => n + 1);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [m.id, m.picture]);
  return m.picture ? (cache.get(m.picture) ?? "") : "";
}

/** A machine's picture, or its initial where it has none. */
export function Avatar({ machine, size }: { machine: Pick<Machine, "id" | "name" | "picture">; size: number }) {
  const src = usePicture(machine);
  const style = { width: size, height: size, fontSize: Math.round(size * 0.45) };
  return src ? <img className="avatar" style={style} src={src} alt="" /> : <span className="avatar" style={style} aria-hidden="true">{machine.name.slice(0, 1).toUpperCase()}</span>;
}

const EDGE = 256;
// What the daemon accepts, with room to spare.
const LIMIT = 150_000;

/** Crop a chosen image to a square and shrink it, as a data URL small enough to keep in the log. */
export async function shrink(file: File): Promise<string> {
  const url = URL.createObjectURL(file);
  try {
    const img = new Image();
    await new Promise((ok, bad) => {
      img.onload = ok;
      img.onerror = () => bad(new Error("that file is not an image this app can read"));
      img.src = url;
    });
    const side = Math.min(img.naturalWidth, img.naturalHeight);
    if (!side) throw new Error("that image is empty");
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = Math.min(EDGE, side);
    const c = canvas.getContext("2d")!;
    const draw = () => c.drawImage(img, (img.naturalWidth - side) / 2, (img.naturalHeight - side) / 2, side, side, 0, 0, canvas.width, canvas.height);
    // PNG keeps a transparent background; a photograph is far smaller as JPEG.
    if (file.type === "image/png") {
      draw();
      const png = canvas.toDataURL("image/png");
      if (png.length <= LIMIT) return png;
    }
    c.fillStyle = "#ffffff";
    c.fillRect(0, 0, canvas.width, canvas.height);
    draw();
    for (const q of [0.86, 0.7, 0.5]) {
      const jpeg = canvas.toDataURL("image/jpeg", q);
      if (jpeg.length <= LIMIT) return jpeg;
    }
    throw new Error("that image is too detailed to shrink enough");
  } finally {
    URL.revokeObjectURL(url);
  }
}
