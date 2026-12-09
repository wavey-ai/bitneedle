/* Bitneedle Packed Ordinal Runtime v1
 * Zero-dependency browser unpacker for packed-spiral Bitneedle Ordinals.
 * Reconstructs exact 576x576 playable Bitneedle PNGs from:
 *   - base image (AVIF / WebP / JPEG)
 *   - spiral-packed.png (RGB PNG of all 4 spiral bands in raster order)
 *   - spiral-mask.png (3-level L8 PNG: 0=transparent, 128=disc, 255=spiral)
 * Supports Side A/B, optional autograph overlay, and Delegate CBOR metadata (/r/metadata/<id>).
 */
(function (root) {
  "use strict";

  const SIZE = 576;

  function normPath(v) {
    if (!v) return "";
    const s = String(v).trim();
    return /^[0-9a-f]{64}i\d+$/i.test(s) ? "/content/" + s : s;
  }

  function loadImg(url) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error("Failed to load " + url));
      img.src = url;
    });
  }

  function readPixels(img) {
    const c = document.createElement("canvas");
    c.width = img.naturalWidth || img.width;
    c.height = img.naturalHeight || img.height;
    const x = c.getContext("2d");
    x.imageSmoothingEnabled = false;
    x.drawImage(img, 0, 0);
    return x.getImageData(0, 0, c.width, c.height);
  }

  // Minimal CBOR decoder for ord /r/metadata/<id> (hex-encoded CBOR JSON string).
  function decodeCborHex(hex) {
    const clean = String(hex || "").replace(/^"|"$/g, "").trim();
    if (!clean || clean.length % 2 !== 0) return null;
    const b = new Uint8Array(clean.length / 2);
    for (let i = 0; i < b.length; i++) b[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16);
    let p = 0;
    const dec = new TextDecoder();
    function readLen(ai) {
      if (ai < 24) return ai;
      if (ai === 24) return b[p++];
      if (ai === 25) { const v = (b[p] << 8) | b[p + 1]; p += 2; return v; }
      if (ai === 26) { const v = ((b[p] << 24) >>> 0) + (b[p + 1] << 16) + (b[p + 2] << 8) + b[p + 3]; p += 4; return v; }
      throw new Error("Unsupported CBOR length " + ai);
    }
    function read() {
      const ib = b[p++], mt = ib >> 5, ai = ib & 31;
      if (mt === 0) return readLen(ai);
      if (mt === 1) return -1 - readLen(ai);
      if (mt === 2) { const n = readLen(ai); const s = b.slice(p, p + n); p += n; return s; }
      if (mt === 3) { const n = readLen(ai); const s = dec.decode(b.subarray(p, p + n)); p += n; return s; }
      if (mt === 4) { const n = readLen(ai), a = []; for (let i = 0; i < n; i++) a.push(read()); return a; }
      if (mt === 5) { const n = readLen(ai), o = {}; for (let i = 0; i < n; i++) o[read()] = read(); return o; }
      if (mt === 7) {
        if (ai === 20) return false;
        if (ai === 21) return true;
        if (ai === 22) return null;
      }
      return null;
    }
    return read();
  }

  function selfInscriptionId() {
    const m = (location.pathname || "").match(/\/(?:content|preview)\/([0-9a-f]{64}i\d+)/i);
    return m ? m[1] : null;
  }

  async function fetchSelfMeta() {
    const id = selfInscriptionId();
    if (!id) return null;
    try {
      const r = await fetch("/r/metadata/" + id);
      if (!r.ok) return null;
      return decodeCborHex(await r.text());
    } catch (_) {
      return null;
    }
  }

  function editionLabel(cfg, cbor) {
    const ed = (cbor && (cbor.ed || cbor.edition)) || cfg.ed;
    if (Array.isArray(ed) && ed.length >= 2) return "#" + ed[0] + " / " + ed[1];
    if (typeof ed === "number") {
      const of = (cbor && (cbor.of || cbor.total)) || cfg.of;
      return of ? "#" + ed + " / " + of : "#" + ed;
    }
    return typeof ed === "string" ? ed : "";
  }

  async function renderSide(side, opts) {
    const [baseImg, packedImg, maskImg, sigImg] = await Promise.all([
      loadImg(normPath(side.base)),
      loadImg(normPath(side.packed)),
      loadImg(normPath(side.mask)),
      opts.sig ? loadImg(normPath(opts.sig)).catch(() => null) : Promise.resolve(null),
    ]);

    const c = document.createElement("canvas");
    c.width = SIZE;
    c.height = SIZE;
    const x = c.getContext("2d");
    x.imageSmoothingEnabled = true;
    x.drawImage(baseImg, 0, 0, SIZE, SIZE);

    // Optional label overlays are drawn BEFORE stamping the spiral mask,
    // so BRD1/BRS1 groove pixels can never be overwritten.
    if (sigImg) {
      const s = 180;
      x.drawImage(sigImg, (SIZE - s) / 2, (SIZE - s) / 2, s, s);
    }
    if (opts.editionText) {
      x.save();
      x.font = "600 11px ui-monospace, SFMono-Regular, Menlo, monospace";
      x.textAlign = "center";
      x.textBaseline = "middle";
      x.fillStyle = "rgba(0,0,0,0.45)";
      x.fillText(opts.editionText, SIZE / 2, SIZE / 2 + 86);
      x.fillStyle = "rgba(255,255,255,0.88)";
      x.fillText(opts.editionText, SIZE / 2, SIZE / 2 + 85);
      x.restore();
    }

    const bd = x.getImageData(0, 0, SIZE, SIZE).data;
    const pd = readPixels(packedImg).data;
    const md = readPixels(maskImg).data;
    const out = new Uint8ClampedArray(SIZE * SIZE * 4);

    for (let i = 0, k = 0; i < SIZE * SIZE; i++) {
      const v = md[i * 4];
      const o = i * 4;
      if (v > 200) {
        out[o] = pd[k];
        out[o + 1] = pd[k + 1];
        out[o + 2] = pd[k + 2];
        out[o + 3] = 255;
        k += 4;
      } else if (v > 64) {
        out[o] = bd[o];
        out[o + 1] = bd[o + 1];
        out[o + 2] = bd[o + 2];
        out[o + 3] = 255;
      }
    }
    return new ImageData(out, SIZE, SIZE);
  }

  async function bootstrap() {
    const el = document.getElementById("bn");
    if (!el) throw new Error("Missing #bn config script");
    const cfg = JSON.parse(el.textContent || "{}");
    const sides = Array.isArray(cfg.sides) && cfg.sides.length
      ? cfg.sides
      : [{ side: "A", base: cfg.base || cfg.b, packed: cfg.packed || cfg.p, mask: cfg.mask || cfg.m }];

    const cbor = await fetchSelfMeta();
    const editionText = editionLabel(cfg, cbor);
    const sig = (cbor && cbor.sig) || cfg.sig || "";

    const style = document.createElement("style");
    style.textContent =
      "html,body{margin:0;height:100%;background:" + (cfg.bg || "#0b0b0d") +
      ";display:grid;place-items:center;overflow:hidden;font:12px/1.3 ui-monospace,SFMono-Regular,Menlo,monospace;color:#eee}" +
      "#bn-c{width:min(576px,94vmin);height:min(576px,94vmin);display:block;border-radius:50%;cursor:pointer;filter:drop-shadow(0 18px 40px #000a)}" +
      "#bn-c.spin{animation:bn-s 1.333s linear infinite}@keyframes bn-s{to{transform:rotate(360deg)}}" +
      "#bn-ui{position:fixed;right:12px;bottom:12px;display:flex;gap:8px;align-items:center}" +
      "#bn-ui button{background:#18181de6;color:#f5f5f5;border:1px solid #333;border-radius:6px;padding:7px 11px;font:inherit;cursor:pointer}" +
      "#bn-ui button:hover{background:#25252d}";
    document.head.appendChild(style);

    const canvas = document.createElement("canvas");
    canvas.id = "bn-c";
    canvas.width = SIZE;
    canvas.height = SIZE;
    const ctx = canvas.getContext("2d");
    canvas.onclick = () => canvas.classList.toggle("spin");

    const ui = document.createElement("div");
    ui.id = "bn-ui";

    let active = 0;
    const cache = new Array(sides.length);

    async function show(idx) {
      active = idx;
      if (!cache[idx]) cache[idx] = await renderSide(sides[idx], { sig, editionText });
      ctx.putImageData(cache[idx], 0, 0);
      if (flipBtn) flipBtn.textContent = "Side " + (sides[idx].side || (idx === 0 ? "A" : "B"));
    }

    let flipBtn = null;
    if (sides.length > 1) {
      flipBtn = document.createElement("button");
      flipBtn.type = "button";
      flipBtn.onclick = () => show((active + 1) % sides.length);
      ui.appendChild(flipBtn);
    }

    const dlBtn = document.createElement("button");
    dlBtn.type = "button";
    dlBtn.textContent = "Download PNG";
    dlBtn.disabled = true;
    dlBtn.onclick = () => {
      const data = cache[active];
      if (!data) return;
      const exp = document.createElement("canvas");
      exp.width = SIZE;
      exp.height = SIZE;
      exp.getContext("2d").putImageData(data, 0, 0);
      exp.toBlob((blob) => {
        if (!blob) return;
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        const s = sides[active].side ? "-side-" + String(sides[active].side).toLowerCase() : "";
        const baseName = (cfg.t || "bitneedle-record").replace(/[^\w.-]+/g, "_");
        a.download = baseName + s + ".bitneedle.png";
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 4000);
      }, "image/png");
    };
    ui.appendChild(dlBtn);

    document.body.replaceChildren(canvas, ui);
    await show(0);
    dlBtn.disabled = false;
  }

  root.BitneedlePackedOrdinal = { bootstrap, renderSide, decodeCborHex, normPath };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => bootstrap().catch((e) => console.error(e)));
  } else {
    bootstrap().catch((e) => console.error(e));
  }
})(typeof globalThis !== "undefined" ? globalThis : window);
