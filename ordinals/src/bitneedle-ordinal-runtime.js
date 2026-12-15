(function attachBitneedleOrdinal(globalScope) {
  "use strict";

  const DEFAULT_SIZE = 576;
  const DEFAULT_START_ANGLE = Math.PI / 2;
  const DEFAULT_BG = "#fafafa";
  const DEFAULT_RECORD = "#000000";
  const DEFAULT_LABEL = "#fafafa";
  const DEFAULT_TEXT = "#000000";
  const DEFAULT_SPIRAL_MODE = "record-core";
  const DEFAULT_LABEL_STYLE = "master";

  // Canonical 576px Bitneedle 1.0 carrier geometry (UK 7.24 mm spindle hole across
  // all three profiles, US 45 38.1 mm dink optional, IEC 60098 Lead-Out Rev 4).
  const PROFILE_GEOMETRY = Object.freeze({
    single45: Object.freeze({
      recordProfile: "single45",
      spindleHoleRadius: 12,
      dinkRadius: 63,
      labelRadius: 151,
      payloadInnerRadius: 177,
      programmeInnerRadius: 175,
      payloadOuterRadius: 280,
      outerRadius: 287,
      outerRimThickness: 4,
      leadInBandThickness: 6,
    }),
    ten: Object.freeze({
      recordProfile: "ten",
      spindleHoleRadius: 8,
      dinkRadius: null,
      labelRadius: 114,
      payloadInnerRadius: 138,
      programmeInnerRadius: 135,
      payloadOuterRadius: 279,
      outerRadius: 287,
      outerRimThickness: 4,
      leadInBandThickness: 7,
    }),
    lp: Object.freeze({
      recordProfile: "lp",
      spindleHoleRadius: 7,
      dinkRadius: null,
      labelRadius: 95,
      payloadInnerRadius: 115,
      programmeInnerRadius: 113,
      payloadOuterRadius: 281,
      outerRadius: 287,
      outerRimThickness: 4,
      leadInBandThickness: 5,
    }),
  });

  const Q16_ONE = 65536n;
  const Q16_HALF = 32768n;
  const TURN_Q24_ONE = 16777216n;
  const TURN_Q24_HALF = 8388608n;
  const DEFAULT_START_TURN_Q24 = 4194304n;
  const TWO_PI_Q16 = 411775n;
  const VARI_PITCH_MAX_DEPTH_Q16 = 29491n;
  const VARI_PITCH_MAX_SHAPE_Q16 = 229376n;
  const U64_MASK = 0xFFFFFFFFFFFFFFFFn;

  const COS_Q24 = Int32Array.from([
    16777216, 16776900, 16775953, 16774374, 16772163, 16769321, 16765847, 16761743,
    16757007, 16751640, 16745643, 16739015, 16731757, 16723869, 16715352, 16706205,
    16696429, 16686025, 16674992, 16663331, 16651044, 16638129, 16624588, 16610420,
    16595628, 16580211, 16564169, 16547504, 16530216, 16512305, 16493773, 16474620,
    16454846, 16434454, 16413442, 16391812, 16369565, 16346702, 16323224, 16299131,
    16274424, 16249104, 16223173, 16196631, 16169479, 16141719, 16113350, 16084375,
    16054795, 16024610, 15993821, 15962431, 15930439, 15897848, 15864658, 15830871,
    15796488, 15761510, 15725939, 15689776, 15653022, 15615678, 15577747, 15539229,
    15500126, 15460440, 15420172, 15379323, 15337895, 15295889, 15253308, 15210152,
    15166424, 15122124, 15077256, 15031819, 14985817, 14939251, 14892122, 14844432,
    14796184, 14747378, 14698017, 14648103, 14597637, 14546622, 14495059, 14442951,
    14390298, 14337104, 14283370, 14229098, 14174291, 14118950, 14063077, 14006675,
    13949745, 13892291, 13834313, 13775814, 13716797, 13657263, 13597215, 13536656,
    13475586, 13414009, 13351928, 13289343, 13226258, 13162675, 13098597, 13034026,
    12968963, 12903413, 12837376, 12770857, 12703856, 12636378, 12568423, 12499995,
    12431097, 12361731, 12291899, 12221604, 12150850, 12079638, 12007971, 11935852,
    11863283, 11790268, 11716809, 11642909, 11568571, 11493797, 11418590, 11342953,
    11266890, 11190402, 11113493, 11036165, 10958422, 10880266, 10801701, 10722729,
    10643353, 10563577, 10483403, 10402834, 10321873, 10240524, 10158790, 10076672,
    9994176, 9911303, 9828057, 9744441, 9660458, 9576112, 9491405, 9406340,
    9320922, 9235152, 9149035, 9062573, 8975771, 8888630, 8801154, 8713348,
    8625213, 8536753, 8447972, 8358873, 8269459, 8179734, 8089701, 7999364,
    7908725, 7817788, 7726557, 7635036, 7543226, 7451133, 7358759, 7266109,
    7173184, 7079990, 6986529, 6892805, 6798821, 6704582, 6610090, 6515349,
    6420363, 6325135, 6229669, 6133968, 6038037, 5941878, 5845495, 5748893,
    5652074, 5555042, 5457801, 5360355, 5262706, 5164860, 5066819, 4968587,
    4870169, 4771567, 4672785, 4573827, 4474698, 4375399, 4275936, 4176312,
    4076531, 3976596, 3876512, 3776281, 3675909, 3575398, 3474752, 3373976,
    3273072, 3172046, 3070900, 2969638, 2868265, 2766783, 2665197, 2563511,
    2461729, 2359854, 2257890, 2155841, 2053710, 1951503, 1849222, 1746871,
    1644455, 1541976, 1439440, 1336849, 1234209, 1131521, 1028791, 926023,
    823219, 720384, 617523, 514638, 411733, 308814, 205882, 102943,
    0,
  ]);

  function clamp(value, min, max, fallback = min) {
    const number = Number(value);
    return Number.isFinite(number) ? Math.max(min, Math.min(max, number)) : fallback;
  }

  function int(value, fallback = 0) {
    const number = Number(value);
    return Number.isFinite(number) ? Math.round(number) : fallback;
  }

  function jsRound(value) {
    return Math.floor(value + 0.5);
  }

  function pick(...values) {
    for (const value of values) {
      if (value !== undefined && value !== null && value !== "") return value;
    }
    return undefined;
  }

  function hasOwn(object, key) {
    return Object.prototype.hasOwnProperty.call(Object(object), key);
  }

  function normalizeProfileName(value) {
    const name = String(value || "single45").trim();
    const lower = name.toLowerCase();
    if (lower === "single45" || lower === "45" || lower === "single" || lower === "7" || lower === "7in" || lower === "seven") return "single45";
    if (lower === "lp" || lower === "album" || lower === "12" || lower === "12in") return "lp";
    if (lower === "ten" || lower === "10" || lower === "10in" || lower === "ten45") return "ten";
    throw new Error(`Unknown Bitneedle record profile: ${value}`);
  }

  function profileGeometry(profile, overrides = {}) {
    const name = normalizeProfileName(profile);
    const base = PROFILE_GEOMETRY[name];
    const geometry = { ...base };
    let customInner = false;
    for (const [key, value] of Object.entries(overrides || {})) {
      if (value !== undefined && value !== null && value !== "") {
        geometry[key] = typeof base[key] === "number" ? int(value, base[key]) : value;
        if (key === "labelRadius" || key === "payloadInnerRadius" || key === "programmeInnerRadius") {
          customInner = true;
        }
      }
    }
    if (customInner && !hasOwn(overrides || {}, "programmeInnerRadius")) {
      geometry.programmeInnerRadius = geometry.payloadInnerRadius;
    }
    geometry.recordProfile = name;
    return geometry;
  }

  function normalizeContentPath(value) {
    if (value == null || value === "") return "";
    const raw = String(value).trim();
    if (!raw) return "";
    if (/^(?:https?:|data:|blob:|ipfs:)/i.test(raw)) return raw;
    if (raw.startsWith("/")) return raw;
    if (/^[0-9a-f]{64}i\d+$/i.test(raw)) return `/content/${raw}`;
    return raw;
  }

  function ordinalPath(path, baseUrl = "") {
    const normalized = normalizeContentPath(path);
    if (!normalized) return "";
    if (/^(?:https?:|data:|blob:|ipfs:)/i.test(normalized)) return normalized;
    if (baseUrl && normalized.startsWith("/content/")) {
      return `${String(baseUrl).replace(/\/+$/, "")}${normalized}`;
    }
    return normalized;
  }

  function normalizeSpiralMode(value) {
    const text = String(value || DEFAULT_SPIRAL_MODE).trim().toLowerCase();
    if (text === "record-core" || text === "rust" || text === "arch" || text === "archimedean") return "record-core";
    if (text === "legacy" || text === "legacy-log" || text === "log" || text === "old") {
      throw new Error("The old logarithmic ordinal spiral is not supported. Use record-core.");
    }
    throw new Error(`Unknown Bitneedle ordinal spiral mode: ${value}`);
  }

  function normalizeLabelStyle(value) {
    const text = String(value || DEFAULT_LABEL_STYLE).trim().toLowerCase();
    if (text === "master" || text === "demo" || text === "original") return "master";
    if (text === "clean" || text === "press" || text === "modern") return "clean";
    throw new Error(`Unknown Bitneedle ordinal label style: ${value}`);
  }

  function loadImage(src, { baseUrl = "", mirrorFallback = true } = {}) {
    const url = ordinalPath(src, baseUrl);
    if (!url) return Promise.resolve(null);
    return new Promise((resolve, reject) => {
      const image = new Image();
      image.crossOrigin = "anonymous";
      image.onload = () => resolve(image);
      image.onerror = () => {
        if (
          mirrorFallback &&
          url.startsWith("https://ordinals.com/content/")
        ) {
          image.onerror = () => reject(new Error(`Failed to load image: ${url}`));
          image.src = url.replace("https://ordinals.com", "https://ord-mirror.magiceden.dev");
          return;
        }
        reject(new Error(`Failed to load image: ${url}`));
      };
      image.src = url;
    });
  }

  function makeCanvas(width = DEFAULT_SIZE, height = DEFAULT_SIZE) {
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, int(width, DEFAULT_SIZE));
    canvas.height = Math.max(1, int(height, DEFAULT_SIZE));
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) throw new Error("Canvas 2D is unavailable.");
    return { canvas, context };
  }

  function imageToImageData(image, {
    cropScanlines = false,
    width = image?.naturalWidth || image?.width,
    height = image?.naturalHeight || image?.height,
  } = {}) {
    if (!image) throw new Error("Cannot read pixels from a missing image.");
    const sourceHeight = Math.max(1, int(height, image.height || 1));
    const sourceWidth = Math.max(1, int(width, image.width || 1));
    const cropTop = cropScanlines && sourceHeight > 4 ? 2 : 0;
    const cropHeight = cropScanlines && sourceHeight > 4 ? sourceHeight - 4 : sourceHeight;
    const { canvas, context } = makeCanvas(sourceWidth, cropHeight);
    context.drawImage(image, 0, cropTop, sourceWidth, cropHeight, 0, 0, sourceWidth, cropHeight);
    return context.getImageData(0, 0, canvas.width, canvas.height);
  }

  function readRgbBlockPixels(imageData, { byteLength, pixelCount, ignoreTransparent = true } = {}) {
    const data = imageData.data;
    const declaredPixelCount = pixelCount || (byteLength ? Math.ceil(Number(byteLength) / 3) : 0);
    const maxPixels = Math.floor(data.length / 4);
    const count = declaredPixelCount > 0 ? Math.min(maxPixels, int(declaredPixelCount)) : maxPixels;
    const out = new Uint8ClampedArray(count * 4);
    let written = 0;
    for (let i = 0; i < maxPixels && written < count; i += 1) {
      const source = i * 4;
      const alpha = data[source + 3];
      if (!declaredPixelCount && ignoreTransparent && alpha === 0) continue;
      const dest = written * 4;
      out[dest] = data[source];
      out[dest + 1] = data[source + 1];
      out[dest + 2] = data[source + 2];
      out[dest + 3] = alpha || 255;
      written += 1;
    }
    return written === count ? out : out.slice(0, written * 4);
  }

  function isqrtU64(n) {
    let rem = n > 0n ? n : 0n;
    let res = 0n;
    let bit = 1n << 62n;
    while (bit > rem) bit >>= 2n;
    while (bit !== 0n) {
      if (rem >= res + bit) {
        rem -= res + bit;
        res = (res >> 1n) + bit;
      } else {
        res >>= 1n;
      }
      bit >>= 2n;
    }
    return res;
  }

  function clampBig(v, lo, hi) {
    return v < lo ? lo : v > hi ? hi : v;
  }

  function remEuclidBig(a, m) {
    const r = a % m;
    return r < 0n ? r + m : r;
  }

  function interpQuarterCosQ24(v) {
    if (v >= 16384) return 0n;
    const idx = v >>> 6;
    const frac = BigInt(v & 63);
    const c0 = BigInt(COS_Q24[idx]);
    const c1 = BigInt(COS_Q24[idx + 1]);
    return ((c0 * (64n - frac)) + (c1 * frac) + 32n) >> 6n;
  }

  function cosTurnQ16ToQ24(turnQ16) {
    const u = Number(remEuclidBig(turnQ16, 65536n));
    switch (u >>> 14) {
      case 0: return interpQuarterCosQ24(u);
      case 1: return -interpQuarterCosQ24(32768 - u);
      case 2: return -interpQuarterCosQ24(u - 32768);
      default: return interpQuarterCosQ24(65536 - u);
    }
  }

  function sinTurnQ16ToQ24(turnQ16) {
    return cosTurnQ16ToQ24(turnQ16 - 16384n);
  }

  function cosSinTurnQ24(angleTurnQ24) {
    const turnQ16 = (angleTurnQ24 + 128n) >> 8n;
    return [cosTurnQ16ToQ24(turnQ16), sinTurnQ16ToQ24(turnQ16)];
  }

  function bValueToPitchPerTurnQ16(bValue) {
    if (!(Number.isFinite(bValue) && bValue > 0)) return 1n;
    const scaled = Math.round(bValue * (2 * Math.PI) * 65536);
    return BigInt(Math.max(1, Math.min(0xFFFFFFFF, scaled)));
  }

  function pxToQ16(px) {
    return BigInt(Math.round(Number(px) * 65536));
  }

  function radiansToTurnQ24(angleRad) {
    if (Math.abs(angleRad - Math.PI / 2) < 1e-12) return DEFAULT_START_TURN_Q24;
    return BigInt(Math.round((angleRad / (2 * Math.PI)) * 16777216));
  }

  function splitmix64(stateObj) {
    stateObj.s = (stateObj.s + 0x9E3779B97F4A7C15n) & U64_MASK;
    let z = stateObj.s;
    z = ((z ^ (z >> 30n)) * 0xBF58476D1CE4E5B9n) & U64_MASK;
    z = ((z ^ (z >> 27n)) * 0x94D049BB133111EBn) & U64_MASK;
    return (z ^ (z >> 31n)) & U64_MASK;
  }

  function drawU16(stateObj) {
    return splitmix64(stateObj) >> 48n;
  }

  function rationalWaveshapeQ16(waveQ16, shapeQ16) {
    if (shapeQ16 <= 0n) return clampBig(waveQ16, -Q16_ONE, Q16_ONE);
    const x = clampBig(waveQ16, -Q16_ONE, Q16_ONE);
    const absX = x < 0n ? -x : x;
    const num = x * (Q16_ONE + shapeQ16);
    const den = Q16_ONE + ((shapeQ16 * absX) >> 16n);
    return clampBig(num / (den > 1n ? den : 1n), -Q16_ONE, Q16_ONE);
  }

  function buildIntegerModulator(family, outerQ16, innerQ16, basePitchQ16) {
    if (!family || family.kind === "archimedean" || family === "archimedean") {
      return () => Q16_ONE;
    }
    if (family.kind === "loudnessVariPitch") {
      const contour = Array.isArray(family.contour)
        ? family.contour.map((v) => Math.max(0, Math.min(15, Number(v) | 0)))
        : [];
      if (!contour.length) return () => Q16_ONE;
      const reqDepthQ16 = clampBig(
        BigInt(Math.round(Number(family.depth || 0) * 65536)),
        0n,
        VARI_PITCH_MAX_DEPTH_Q16,
      );
      const headroomQ16 = basePitchQ16 > Q16_ONE ? basePitchQ16 - Q16_ONE : 0n;
      const maxSafeQ16 = clampBig(
        (headroomQ16 * Q16_ONE) / (basePitchQ16 > 1n ? basePitchQ16 : 1n),
        0n,
        VARI_PITCH_MAX_DEPTH_Q16,
      );
      const effDepthQ16 = reqDepthQ16 < maxSafeQ16 ? reqDepthQ16 : maxSafeQ16;
      if (effDepthQ16 <= 0n) return () => Q16_ONE;
      let sumQ12 = 0n;
      for (const v of contour) sumQ12 += BigInt(v) << 12n;
      const meanCQ12 = sumQ12 / BigInt(contour.length);
      const last = contour.length - 1;
      return (sweptTurnQ24) => {
        const s = sweptTurnQ24 > 0n ? sweptTurnQ24 : 0n;
        const turnIdx = Number(s >> 24n);
        const fracQ12 = (s >> 12n) & 0xFFFn;
        const i0 = Math.min(turnIdx, last);
        const i1 = Math.min(turnIdx + 1, last);
        const c0Q12 = BigInt(contour[i0]) << 12n;
        const c1Q12 = BigInt(contour[i1]) << 12n;
        const cQ12 = ((c0Q12 * (4096n - fracQ12)) + (c1Q12 * fracQ12)) >> 12n;
        const devQ16 = clampBig(((cQ12 - meanCQ12) * Q16_ONE) / 30720n, -Q16_ONE, Q16_ONE);
        const f = Q16_ONE + ((effDepthQ16 * devQ16) >> 16n);
        return f > Q16_HALF ? f : Q16_HALF;
      };
    }
    if (family.kind === "variPitch") {
      const seed = BigInt(family.seed || 0) & U64_MASK;
      const depthQ16 = clampBig(BigInt(Math.round(Number(family.depth || 0) * 65536)), 0n, VARI_PITCH_MAX_DEPTH_Q16);
      const maxFire = VARI_PITCH_MAX_DEPTH_Q16 > depthQ16 ? VARI_PITCH_MAX_DEPTH_Q16 - depthQ16 : 0n;
      const fireQ16 = clampBig(BigInt(Math.round(Number(family.fire || 0) * 65536)), 0n, maxFire);
      const defQ16 = clampBig(BigInt(Math.round(Number(family.definition || 0) * 65536)), 0n, Q16_ONE);
      const shapeQ16 = (VARI_PITCH_MAX_SHAPE_Q16 * defQ16 + Q16_HALF) >> 16n;
      const spanQ16 = outerQ16 > innerQ16 ? outerQ16 - innerQ16 : 0n;
      const rawSweep = (spanQ16 * Q16_ONE) / (basePitchQ16 > 1n ? basePitchQ16 : 1n);
      const sweepTurnsQ16 = rawSweep > Q16_ONE ? rawSweep : Q16_ONE;
      const tuning = family.tuning || {};
      const wave1Q8 = clampBig(BigInt(Math.round(Number(tuning.waveOneCycles ?? 5.4) * 256)), 26n, 15360n);
      const wave2Q8 = clampBig(BigInt(Math.round(Number(tuning.waveTwoCycles ?? 2.2) * 256)), 26n, 15360n);
      const balanceQ16 = clampBig(BigInt(Math.round(Number(tuning.waveBalance ?? 0.62) * 65536)), 0n, Q16_ONE);
      const auraWidthQ16 = clampBig(BigInt(Math.round(Number(tuning.auraWidth ?? 0.3) * 65536)), 3277n, 58982n);
      const fireCyclesQ8 = clampBig(BigInt(Math.round(Number(tuning.fireCycles ?? 14.0) * 256)), 128n, 30720n);
      const placement = String(family.placement || "even").toLowerCase();

      const character = { s: seed >> 32n };
      const p1Base = drawU16(character);
      const p2Base = drawU16(character);
      const c1BendQ16 = 60293n + ((10486n * drawU16(character)) >> 16n);
      const c2BendQ16 = 60293n + ((10486n * drawU16(character)) >> 16n);
      const cycles1Q16 = ((wave1Q8 << 8n) * c1BendQ16) >> 16n;
      const cycles2Q16 = ((wave2Q8 << 8n) * c2BendQ16) >> 16n;

      const micro = { s: (seed & 0xFFFFFFFFn) | 0x5EED000000000000n };
      const j1Q16 = Q16_ONE + (((drawU16(micro) - Q16_HALF) * 2621n) >> 16n);
      const j2Q16 = Q16_ONE + (((drawU16(micro) - Q16_HALF) * 2621n) >> 16n);
      const d1Q16 = ((drawU16(micro) - Q16_HALF) * 1044n) >> 16n;
      const d2Q16 = ((drawU16(micro) - Q16_HALF) * 1044n) >> 16n;

      drawU16(character);
      const fireJitterQ16 = Q16_ONE + (((drawU16(character) - Q16_HALF) * 2621n) >> 16n);
      const firePhaseQ16 = drawU16(character);

      const rawP1 = (((sweepTurnsQ16 * Q16_ONE) / (cycles1Q16 > 1n ? cycles1Q16 : 1n)) * j1Q16) >> 16n;
      const rawP2 = (((sweepTurnsQ16 * Q16_ONE) / (cycles2Q16 > 1n ? cycles2Q16 : 1n)) * j2Q16) >> 16n;
      const p1TurnsQ16 = rawP1 > 150733n ? rawP1 : 150733n;
      const p2TurnsQ16 = rawP2 > 242483n ? rawP2 : 242483n;
      const rawFireBase = (sweepTurnsQ16 * 256n) / (fireCyclesQ8 > 1n ? fireCyclesQ8 : 1n);
      const fireBase = rawFireBase > 150733n ? rawFireBase : 150733n;
      const rawFirePeriod = (fireBase * fireJitterQ16) >> 16n;
      const firePeriodTurnsQ16 = rawFirePeriod > 150733n ? rawFirePeriod : 150733n;
      const phase1Q16 = remEuclidBig(p1Base + d1Q16, Q16_ONE);
      const phase2Q16 = remEuclidBig(p2Base + d2Q16, Q16_ONE);
      const weight1Q16 = balanceQ16;
      const weight2Q16 = Q16_ONE - balanceQ16;

      return (sweptTurnQ24) => {
        const sweptTurnQ16 = sweptTurnQ24 >> 8n;
        const arg1Q16 = ((sweptTurnQ16 * Q16_ONE) / p1TurnsQ16) + phase1Q16;
        const arg2Q16 = ((sweptTurnQ16 * Q16_ONE) / p2TurnsQ16) + phase2Q16;
        const s1Q16 = sinTurnQ16ToQ24(arg1Q16) >> 8n;
        const s2Q16 = sinTurnQ16ToQ24(arg2Q16) >> 8n;
        const combinedQ16 = ((weight1Q16 * s1Q16) + (weight2Q16 * s2Q16)) >> 16n;
        const waveQ16 = rationalWaveshapeQ16(combinedQ16, shapeQ16);
        let fireTermQ16 = 0n;
        if (fireQ16 > 0n && placement !== "even") {
          const towardQ16 = clampBig((sweptTurnQ16 * Q16_ONE) / sweepTurnsQ16, 0n, Q16_ONE);
          const wQ16 = auraWidthQ16 > 1n ? auraWidthQ16 : 1n;
          const w15Q16 = (wQ16 * 3n) >> 1n;
          const riseQ16 = placement === "inner"
            ? clampBig(((towardQ16 - (Q16_ONE - w15Q16)) * Q16_ONE) / wQ16, 0n, Q16_ONE)
            : clampBig(((w15Q16 - towardQ16) * Q16_ONE) / wQ16, 0n, Q16_ONE);
          const rise2Q16 = (riseQ16 * riseQ16) >> 16n;
          const smoothQ16 = (rise2Q16 * (3n * Q16_ONE - 2n * riseQ16)) >> 16n;
          const fArgQ16 = ((sweptTurnQ16 * Q16_ONE) / firePeriodTurnsQ16) + firePhaseQ16;
          const fSinQ16 = sinTurnQ16ToQ24(fArgQ16) >> 8n;
          const fWaveQ16 = rationalWaveshapeQ16(fSinQ16, shapeQ16);
          const auraFireQ16 = (fireQ16 * smoothQ16) >> 16n;
          fireTermQ16 = (auraFireQ16 * fWaveQ16) >> 16n;
        }
        const f = Q16_ONE + ((depthQ16 * waveQ16) >> 16n) + fireTermQ16;
        return f > 4096n ? f : 4096n;
      };
    }
    return () => Q16_ONE;
  }

  function joinGrooveChain(ordered, width, start = 0) {
    if (start >= ordered.length) return;
    const adjacent = (left, right) => {
      const lx = left % width;
      const ly = (left / width) | 0;
      const rx = right % width;
      const ry = (right / width) | 0;
      return Math.abs(lx - rx) <= 1 && Math.abs(ly - ry) <= 1;
    };
    const kept = [];
    const protect = start > 0 ? 1 : 0;
    if (start > 0) kept.push(ordered[start - 1]);
    for (let idx = start; idx < ordered.length; idx += 1) {
      kept.push(ordered[idx]);
      while (kept.length >= 3) {
        const middle = kept.length - 2;
        if (middle < protect) break;
        if (adjacent(kept[kept.length - 3], kept[kept.length - 1])) {
          kept.splice(middle, 1);
        } else {
          break;
        }
      }
    }
    ordered.length = start - protect;
    for (let i = 0; i < kept.length; i += 1) ordered.push(kept[i]);
  }

  function arcStepTurnQ24(radiusQ16, localPitchQ16, pixelGapQ12) {
    const r = radiusQ16 > 0n ? radiusQ16 : 0n;
    const p = localPitchQ16 > 1n ? localPitchQ16 : 1n;
    const g = pixelGapQ12 > 1n ? pixelGapQ12 : 1n;
    const circQ12 = ((r * TWO_PI_Q16) + Q16_HALF) >> 20n;
    const pitchQ12 = (p + 8n) >> 4n;
    const hypSq = circQ12 * circQ12 + pitchQ12 * pitchQ12;
    const arcQ12 = isqrtU64(hypSq) || 1n;
    const step = (g << 24n) / arcQ12;
    return step > 1n ? step : 1n;
  }

  function traceRecordSpiral({
    width = DEFAULT_SIZE,
    height = DEFAULT_SIZE,
    bValue,
    pitch,
    spiralFamily,
    startAngle = DEFAULT_START_ANGLE,
    pixelGap = 1,
    clockwise = false,
    outerRadius,
    innerRadius = 0,
  }) {
    const centerX = width / 2;
    const centerY = height / 2;
    const maxOuter = Math.min(width, height) / 2 - 1;
    const resolvedPitch = Number(pitch || bValue);
    if (!(resolvedPitch > 0)) throw new Error("A positive spiral pitch is required.");
    const boundedOuter = Math.min(Number(outerRadius), maxOuter);
    const boundedInner = Math.max(0, Number(innerRadius) || 0);

    const outerQ16 = pxToQ16(boundedOuter);
    const rawInnerQ16 = pxToQ16(boundedInner);
    const innerQ16 = rawInnerQ16 > 0n ? rawInnerQ16 : 0n;
    const basePitchQ16 = bValueToPitchPerTurnQ16(resolvedPitch);
    const startTurnQ24 = radiansToTurnQ24(startAngle);
    const rawGapQ12 = BigInt(Math.round(Number(pixelGap) * 4096));
    const pixelGapQ12 = rawGapQ12 > 1n ? rawGapQ12 : 1n;
    const centerXQ16 = BigInt(width) << 15n;
    const centerYQ16 = BigInt(height) << 15n;

    const occupied = new Uint8Array(width * height);
    const ordered = [];
    const factorFn = buildIntegerModulator(spiralFamily, outerQ16, innerQ16, basePitchQ16);

    let sweptTurnQ24 = 0n;
    let effTurnQ24 = 0n;
    let radiusQ16 = outerQ16;
    let angleTurnQ24 = startTurnQ24;

    while (radiusQ16 >= innerQ16) {
      const rawFactor = factorFn(sweptTurnQ24);
      const factorQ16 = rawFactor > 1n ? rawFactor : 1n;
      const localPitchQ16 = ((basePitchQ16 * factorQ16) + Q16_HALF) >> 16n;

      const [cosQ24, sinQ24] = cosSinTurnQ24(angleTurnQ24);
      const dxQ16 = ((radiusQ16 * cosQ24) + TURN_Q24_HALF) >> 24n;
      const dyQ16 = ((radiusQ16 * sinQ24) + TURN_Q24_HALF) >> 24n;
      const x = Number((centerXQ16 + dxQ16 + Q16_HALF) >> 16n);
      const y = Number((centerYQ16 - dyQ16 + Q16_HALF) >> 16n);
      if (x >= 0 && x < width && y >= 0 && y < height) {
        const pixelIndex = y * width + x;
        if (occupied[pixelIndex] === 0) {
          occupied[pixelIndex] = 1;
          ordered.push(pixelIndex);
        }
      }

      const dTurnQ24 = arcStepTurnQ24(radiusQ16, localPitchQ16 > 1n ? localPitchQ16 : 1n, pixelGapQ12);
      sweptTurnQ24 += dTurnQ24;
      effTurnQ24 += ((dTurnQ24 * factorQ16) + Q16_HALF) >> 16n;
      angleTurnQ24 = clockwise ? startTurnQ24 - sweptTurnQ24 : startTurnQ24 + sweptTurnQ24;

      const turnsWhole = effTurnQ24 >> 24n;
      const turnsFrac = effTurnQ24 & 0xFFFFFFn;
      const descentQ16 = basePitchQ16 * turnsWhole + (((basePitchQ16 * turnsFrac) + TURN_Q24_HALF) >> 24n);
      radiusQ16 = outerQ16 - descentQ16;
    }

    joinGrooveChain(ordered, width, 0);
    return { occupied, ordered, centerX, centerY };
  }

  function buildPayloadSpiralIndices({
    width,
    height,
    bValue,
    geometry,
    clockwise = false,
    spiralFamily,
  }) {
    const outer = Number(geometry.payloadOuterRadius);
    const inner = Number(geometry.programmeInnerRadius ?? geometry.payloadInnerRadius);
    const traced = traceRecordSpiral({
      width,
      height,
      bValue,
      spiralFamily,
      clockwise,
      outerRadius: outer,
      innerRadius: 0,
    });
    const inner2 = 2 * inner;
    const innerSq4x = inner2 * inner2;
    const outer2 = 2 * outer;
    const outerSq4x = outer2 * outer2;
    const indices = [];
    for (const pixelIndex of traced.ordered) {
      if (traced.occupied[pixelIndex] === 0) continue;
      const x = pixelIndex % width;
      const y = (pixelIndex / width) | 0;
      const dx2 = 2 * x - width;
      const dy2 = 2 * y - height;
      const distSq4x = dx2 * dx2 + dy2 * dy2;
      if (distSq4x > innerSq4x && distSq4x < outerSq4x) {
        indices.push(pixelIndex);
      }
    }
    return indices;
  }

  function countAnnulusPixels(width, height, geometry) {
    const outer = Number(geometry.payloadOuterRadius);
    const inner = Number(geometry.programmeInnerRadius ?? geometry.payloadInnerRadius);
    const inner2 = 2 * inner;
    const innerSq4x = inner2 * inner2;
    const outer2 = 2 * outer;
    const outerSq4x = outer2 * outer2;
    let count = 0;
    for (let y = 0; y < height; y += 1) {
      const dy2 = 2 * y - height;
      const dySq = dy2 * dy2;
      for (let x = 0; x < width; x += 1) {
        const dx2 = 2 * x - width;
        const distSq4x = dx2 * dx2 + dySq;
        if (distSq4x > innerSq4x && distSq4x < outerSq4x) count += 1;
      }
    }
    return count;
  }

  function unpackToneFieldCells(gridSize, packedBytes) {
    const n = Number(gridSize) | 0;
    if (n < 1 || n > 64) throw new Error(`ToneField gridSize ${gridSize} is out of bounds`);
    const bytes = packedBytes instanceof Uint8Array ? packedBytes : new Uint8Array(packedBytes);
    const totalBits = bytes.length * 8;
    let bitPos = 0;
    const readBit = () => {
      if (bitPos >= totalBits) throw new Error("Truncated ToneField bitstream");
      const b = bytes[bitPos >>> 3];
      const shift = 7 - (bitPos & 7);
      bitPos += 1;
      return (b >>> shift) & 1;
    };
    const readBits = (count) => {
      let val = 0;
      for (let k = 0; k < count; k += 1) val = (val << 1) | readBit();
      return val;
    };
    const totalChannels = n * n * 3;
    const zValues = [];
    let prevZeroSpace = false;
    while (zValues.length < totalChannels) {
      if (readBit() === 0) {
        if (prevZeroSpace) throw new Error("Non-canonical unmerged zero run in ToneField");
        if (readBit() === 0) {
          zValues.push(0);
          prevZeroSpace = true;
        } else {
          const count = readBits(6) + 2;
          if (zValues.length + count > totalChannels) throw new Error("ToneField zero run overflow");
          for (let k = 0; k < count; k += 1) zValues.push(0);
          prevZeroSpace = count < 65;
        }
      } else {
        prevZeroSpace = false;
        if (readBit() === 0) zValues.push(1 + readBits(1));
        else if (readBit() === 0) zValues.push(3 + readBits(2));
        else if (readBit() === 0) zValues.push(7 + readBits(3));
        else if (readBit() === 0) zValues.push(15 + readBits(4));
        else zValues.push(31);
      }
    }
    if (totalBits - bitPos >= 8) throw new Error("Trailing bytes in ToneField bitstream");
    for (let pos = bitPos; pos < totalBits; pos += 1) {
      if (((bytes[pos >>> 3] >>> (7 - (pos & 7))) & 1) !== 0) {
        throw new Error("Non-zero padding bit in ToneField bitstream");
      }
    }
    const deq5 = (q) => Math.floor((Math.min(31, q) * 255 + 15) / 31);
    const cells = Array.from({ length: n * n }, () => [0, 0, 0]);
    const plane = new Uint8Array(n * n);
    let zIdx = 0;
    for (let ch = 0; ch < 3; ch += 1) {
      plane.fill(0);
      for (let gy = 0; gy < n; gy += 1) {
        for (let gx = 0; gx < n; gx += 1) {
          let pred = 16;
          if (gx > 0 && gy === 0) pred = plane[gx - 1];
          else if (gx === 0 && gy > 0) pred = plane[(gy - 1) * n];
          else if (gx > 0 && gy > 0) {
            const cg = plane[gy * n + (gx - 1)] + plane[(gy - 1) * n + gx] - plane[(gy - 1) * n + (gx - 1)];
            pred = Math.max(0, Math.min(31, cg));
          }
          const z = zValues[zIdx++];
          const s = (z & 1) === 0 ? (z >>> 1) : -((z + 1) >>> 1);
          const q = (((pred + s) % 32) + 32) % 32;
          plane[gy * n + gx] = q;
          cells[gy * n + gx][ch] = deq5(q);
        }
      }
    }
    return cells;
  }

  function estimateBValue(pixelCount, geometry) {
    const inner = geometry.payloadInnerRadius;
    const outer = geometry.payloadOuterRadius;
    const annulusArea = Math.max(1, outer * outer - inner * inner);
    return Math.max(1e-7, annulusArea / (2 * Math.max(1, pixelCount)));
  }

  function fitBValue(pixelCount, {
    width = DEFAULT_SIZE,
    height = DEFAULT_SIZE,
    geometry,
    initialBValue,
    iterations = 14,
  }) {
    const target = Math.max(1, int(pixelCount, 1));
    const capacity = countAnnulusPixels(width, height, geometry);
    let lowB = Math.max(1e-7, Number(initialBValue) || estimateBValue(target, geometry));
    let highB = lowB;
    let low = buildPayloadSpiralIndices({ width, height, bValue: lowB, geometry }).length;
    let high = low;

    while (low < target && lowB > 1e-7) {
      highB = lowB;
      high = low;
      lowB = Math.max(1e-7, lowB / 1.35);
      low = buildPayloadSpiralIndices({ width, height, bValue: lowB, geometry }).length;
      if (lowB <= 1e-7) break;
    }
    while (high > target && highB < 10) {
      lowB = highB;
      low = high;
      highB *= 1.35;
      high = buildPayloadSpiralIndices({ width, height, bValue: highB, geometry }).length;
      if (highB > 10) break;
    }

    let best = { bValue: lowB, count: low, distance: Math.abs(target - low) };
    const consider = (bValue, count) => {
      const distance = Math.abs(target - count);
      if (
        distance < best.distance ||
        (distance === best.distance && count >= target && best.count < target)
      ) {
        best = { bValue, count, distance };
      }
    };
    consider(highB, high);
    for (let i = 0; i < iterations; i += 1) {
      const midB = (lowB + highB) / 2;
      const mid = buildPayloadSpiralIndices({ width, height, bValue: midB, geometry }).length;
      consider(midB, mid);
      if (mid >= target) lowB = midB;
      else highB = midB;
    }

    return { ...best, capacity };
  }

  function drawCenteredImage(context, image, x, y, width, height, { cover = true } = {}) {
    if (!image) return;
    const sourceWidth = image.naturalWidth || image.width;
    const sourceHeight = image.naturalHeight || image.height;
    const targetRatio = width / height;
    const sourceRatio = sourceWidth / sourceHeight;
    let sx = 0;
    let sy = 0;
    let sw = sourceWidth;
    let sh = sourceHeight;
    if (cover ? sourceRatio > targetRatio : sourceRatio < targetRatio) {
      sw = sourceHeight * targetRatio;
      sx = (sourceWidth - sw) / 2;
    } else {
      sh = sourceWidth / targetRatio;
      sy = (sourceHeight - sh) / 2;
    }
    context.drawImage(image, sx, sy, sw, sh, x, y, width, height);
  }

  function drawCircle(context, x, y, radius, fill, stroke, lineWidth = 1) {
    context.beginPath();
    context.arc(x, y, Math.max(0, radius), 0, Math.PI * 2);
    if (fill) {
      context.fillStyle = fill;
      context.fill();
    }
    if (stroke) {
      context.strokeStyle = stroke;
      context.lineWidth = lineWidth;
      context.stroke();
    }
  }

  function drawCurvedText(context, text, {
    centerX,
    centerY,
    radius,
    color,
    font = "6pt sans-serif",
    startAngle = -Math.PI,
    endAngle = Math.PI,
  }) {
    const chars = Array.from(String(text || ""));
    if (!chars.length) return;
    context.save();
    context.fillStyle = color;
    context.font = font;
    context.textAlign = "center";
    context.textBaseline = "middle";
    const span = endAngle - startAngle;
    const step = span / chars.length;
    for (let i = 0; i < chars.length; i += 1) {
      const angle = startAngle + i * step;
      const x = centerX + radius * Math.cos(angle);
      const y = centerY + radius * Math.sin(angle);
      context.save();
      context.translate(x, y);
      context.rotate(angle + Math.PI / 2);
      context.fillText(chars[i], 0, 0);
      context.restore();
    }
    context.restore();
  }

  function drawLabel(context, manifest, loaded) {
    const { width, height, geometry, label } = manifest;
    const cx = width / 2;
    const cy = height / 2;
    const labelRadius = Number(label.radius || geometry.labelRadius);
    drawCircle(context, cx, cy, labelRadius + 10, label.borderColor || manifest.recordColor);
    drawCircle(context, cx, cy, labelRadius, label.background || manifest.labelColor);

    if (loaded.labelArtwork) {
      context.save();
      context.beginPath();
      context.arc(cx, cy, Math.max(1, labelRadius - 12), 0, Math.PI * 2);
      context.clip();
      context.globalAlpha = clamp(label.artworkOpacity, 0, 1, 0.3);
      drawCenteredImage(
        context,
        loaded.labelArtwork,
        cx - labelRadius,
        cy - labelRadius,
        labelRadius * 2,
        labelRadius * 2,
      );
      context.restore();
    }

    context.save();
    context.fillStyle = label.textColor || manifest.textColor;
    context.textAlign = "center";
    context.textBaseline = "middle";

    if (label.side) {
      context.fillStyle = label.sideColor || "#ff2c2c";
      context.font = "bold 80px sans-serif";
      context.fillText(String(label.side).toUpperCase(), cx, cy + 4);
      context.fillStyle = label.textColor || manifest.textColor;
      context.font = "bold 8pt sans-serif";
      context.textAlign = "start";
      context.textBaseline = "alphabetic";
      context.fillText("ADVANCE", cx - 89, cy - 80);
      context.fillText("PRESSING", cx - 90, cy - 70);
      context.textAlign = "center";
      context.textBaseline = "middle";
    }

    context.font = label.titleFont || "bold 14pt sans-serif";
    if (label.title) context.fillText(String(label.title).toUpperCase(), cx, cy + 70);
    context.font = label.subtitleFont || "6pt sans-serif";
    if (label.subtitle) context.fillText(label.subtitle, cx, cy + 85);
    context.font = label.artistFont || "bold 15pt sans-serif";
    if (label.artist) context.fillText(String(label.artist).toUpperCase(), cx, cy + 108);

    context.font = "bold 7pt sans-serif";
    context.fillText(label.masterText || "BTC MASTER", cx - 90, cy - 20);
    context.font = "bold 9pt arial";
    context.fillText(label.stereoText || "STEREO", cx - 96, cy - 6);
    context.font = "bold 7pt sans-serif";
    context.fillText(label.codecText || "ENCODEC 48", cx - 91, cy + 8);
    context.font = "7pt sans-serif";
    if (label.duration) context.fillText(`Time: ${label.duration}`, cx - 98, cy + 26);

    if (label.rightText) {
      context.textAlign = "right";
      context.font = "6pt sans-serif";
      String(label.rightText).split("\n").forEach((line, index) => {
        context.fillText(line, cx + 120, cy - 20 + 8 * index);
      });
    }
    if (label.leftText) {
      context.textAlign = "right";
      context.font = "6pt sans-serif";
      String(label.leftText).split("\n").forEach((line, index) => {
        context.fillText(line, cx - 94, cy + 42 + 8 * index);
      });
    }
    if (label.publisherYear) {
      context.textAlign = "left";
      context.font = "7pt sans-serif";
      context.fillText("℗", cx + 90, cy + 20);
      context.font = "6pt sans-serif";
      context.fillText(String(label.publisherYear), cx + 108, cy + 19);
    }
    context.restore();

    const runout = pick(label.runoutText, label.ordinalText);
    if (runout) {
      drawCurvedText(context, runout, {
        centerX: cx,
        centerY: cy,
        radius: Math.max(1, labelRadius - 10),
        color: label.textColor || manifest.textColor,
      });
    }

    const holeRadius = manifest.dink && geometry.dinkRadius
      ? geometry.dinkRadius
      : geometry.spindleHoleRadius;
    drawCircle(context, cx, cy, holeRadius, "#ffffff", "#dddddd", 2);
  }

  function drawMasterLabel(context, manifest, loaded) {
    const { width, height, geometry, label } = manifest;
    const cx = width / 2;
    const cy = height / 2;
    const labelRadius = Number(label.radius || geometry.labelRadius);
    const textColor = label.textColor || manifest.textColor;

    context.fillStyle = manifest.recordColor;
    context.beginPath();
    context.arc(cx, cy, labelRadius + 10, 0, Math.PI * 2);
    context.fill();

    context.fillStyle = label.background || manifest.labelColor;
    context.beginPath();
    context.arc(cx, cy, labelRadius, 0, Math.PI * 2);
    context.fill();

    context.textAlign = "center";
    context.textBaseline = "middle";

    if (label.side) {
      context.fillStyle = "#a9b0b4";
      context.font = "bold 8pt sans-serif";
      context.textAlign = "start";
      context.textBaseline = "alphabetic";
      context.fillText("ADVANCE", cx - 89, cy - 80);
      context.fillText("PRESSING", cx - 90, cy - 70);
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillStyle = label.sideColor || "#ff2c2c";
      context.font = "bold 80px sans-serif";
      context.fillText(String(label.side).toUpperCase(), cx, cy + 4);
    }

    context.fillStyle = textColor;
    context.font = "bold 14pt sans-serif";
    if (label.title) context.fillText(String(label.title).toUpperCase(), cx, cy + 70);
    context.font = "6pt sans-serif";
    if (label.subtitle) context.fillText(label.subtitle, cx, cy + 85);
    context.font = "bold 15pt sans-serif";
    if (label.artist) context.fillText(String(label.artist).toUpperCase(), cx, cy + 108);

    context.font = "bold 7pt sans-serif";
    context.fillText(label.masterText || "BTC MASTER", cx - 90, cy - 20);
    context.font = "bold 9pt arial";
    context.fillText(label.stereoText || "STEREO", cx - 96, cy - 6);
    context.font = "bold 7pt sans-serif";
    context.fillText(label.codecText || "ENCODEC 48", cx - 91, cy + 8);
    context.font = "7pt sans-serif";
    if (label.duration) context.fillText(`Time: ${label.duration}`, cx - 98, cy + 26);
    if (label.publisherYear) {
      context.font = "12pt sans-serif";
      context.fillText("℗ ", cx + 90, cy + 20);
      context.font = "7pt sans-serif";
      context.fillText(String(label.publisherYear), cx + 108, cy + 19);
    }

    context.font = "6pt sans-serif";
    if (label.leftText) context.fillText(label.leftText, cx - 94, cy + 42);
    if (label.minedBy) {
      context.textAlign = "right";
      ["Mined by", label.minedBy].forEach((line, index) => {
        context.fillText(line, cx + 110, cy - 40 + 8 * index);
      });
    }
    if (label.rightText) {
      context.textAlign = "right";
      String(label.rightText).split("\n").forEach((line, index) => {
        context.fillText(line, cx + 120, cy - 20 + 8 * index);
      });
    }

    context.textAlign = "center";
    const runout = labelRunoutText(label);
    if (runout) {
      drawCurvedText(context, runout, {
        centerX: cx,
        centerY: cy,
        radius: Math.max(1, labelRadius - 10),
        color: textColor,
      });
    }

    const holeRadius = manifest.dink && geometry.dinkRadius
      ? geometry.dinkRadius
      : geometry.spindleHoleRadius;
    context.beginPath();
    context.arc(cx, cy, holeRadius, 0, Math.PI * 2);
    context.fill();

    if (loaded.artwork) {
      const scale = 0.8 + 0.2 * clamp(label.artworkOpacity, 0, 1, 0.4);
      const targetWidth = loaded.artwork.width * scale;
      const targetHeight = loaded.artwork.height * scale;
      context.drawImage(
        loaded.artwork,
        cx + 30 - targetWidth / 2,
        cy + 40 - targetHeight / 2,
        targetWidth,
        targetHeight,
      );
    }

    if (loaded.labelArtwork) {
      context.save();
      context.globalAlpha = 0.4;
      context.globalCompositeOperation = "color-dodge";
      context.drawImage(
        loaded.labelArtwork,
        width / 2 - loaded.labelArtwork.width / 2,
        height / 2 - loaded.labelArtwork.height / 2,
      );
      context.restore();
    }

    context.beginPath();
    context.arc(cx, cy, holeRadius, 0, Math.PI * 2);
    context.fillStyle = "#fff";
    context.fill();
    context.strokeStyle = "#ddd";
    context.lineWidth = 2;
    context.stroke();
  }

  function labelRunoutText(label) {
    const direct = pick(label.runoutText, label.ordinalText);
    if (direct) return direct;
    const ordinal = pick(label.ordinalNumber, label.ordinal);
    const satoshi = label.satoshi;
    const block = label.block;
    if (ordinal || satoshi || block) {
      return `#${ordinal || ""} • Satoshi ${satoshi || ""} • Block ${block || ""} • `;
    }
    return "";
  }

  function parseManifest(input) {
    if (typeof input !== "string") return { ...(input || {}) };
    try {
      return JSON.parse(input);
    } catch (error) {
      throw new Error(`Invalid Bitneedle ordinal JSON: ${error.message}`);
    }
  }

  function validationIssues(manifest) {
    const issues = [];
    const add = (path, message) => issues.push({ path, message });
    const geometry = manifest.geometry || {};
    const radiusLimit = Math.min(manifest.width, manifest.height) / 2;

    if (!manifest.assets?.rgbBlock) add("assets.rgbBlock", "RGB block image path is required.");
    if (!(manifest.width > 0 && manifest.width <= 4096)) add("width", "Width must be between 1 and 4096.");
    if (!(manifest.height > 0 && manifest.height <= 4096)) add("height", "Height must be between 1 and 4096.");
    if (manifest.bValue !== undefined && !(Number(manifest.bValue) > 0)) add("bValue", "Spiral b-value must be positive.");
    if (manifest.payload?.byteLength !== undefined && !(Number(manifest.payload.byteLength) > 0)) add("payload.byteLength", "Byte length must be positive.");
    if (manifest.payload?.pixelCount !== undefined && !(Number(manifest.payload.pixelCount) > 0)) add("payload.pixelCount", "Pixel count must be positive.");
    if (!(Number(geometry.outerRadius) > 0 && Number(geometry.outerRadius) <= radiusLimit)) add("geometry.outerRadius", "Outer radius must fit inside the canvas.");
    if (!(Number(geometry.payloadInnerRadius) >= 0)) add("geometry.payloadInnerRadius", "Payload inner radius must be non-negative.");
    if (!(Number(geometry.payloadOuterRadius) > Number(geometry.payloadInnerRadius))) add("geometry.payloadOuterRadius", "Payload outer radius must exceed payload inner radius.");
    if (!(Number(geometry.payloadOuterRadius) <= Number(geometry.outerRadius))) add("geometry.payloadOuterRadius", "Payload outer radius must not exceed outer radius.");
    if (!(Number(geometry.labelRadius) >= 0 && Number(geometry.labelRadius) < Number(geometry.payloadInnerRadius))) add("geometry.labelRadius", "Label radius must be smaller than payload inner radius.");
    if (!(Number(geometry.spindleHoleRadius) >= 0 && Number(geometry.spindleHoleRadius) < Number(geometry.labelRadius))) add("geometry.spindleHoleRadius", "Spindle radius must be smaller than label radius.");

    return issues;
  }

  function validateManifest(input, { throwOnError = false } = {}) {
    const manifest = input?.assets && input?.geometry
      ? input
      : normalizeManifest(input, { validate: false });
    const issues = validationIssues(manifest);
    if (throwOnError && issues.length) {
      const summary = issues.map((issue) => `${issue.path}: ${issue.message}`).join("; ");
      throw new Error(`Invalid Bitneedle ordinal manifest: ${summary}`);
    }
    return { ok: issues.length === 0, issues, manifest };
  }

  function geometryOverrides(manifest) {
    const base = PROFILE_GEOMETRY[manifest.profile];
    const overrides = {};
    for (const [key, value] of Object.entries(manifest.geometry || {})) {
      if (key !== "recordProfile" && value !== base?.[key]) overrides[key] = value;
    }
    return overrides;
  }

  function hasKeys(object) {
    return !!object && Object.keys(object).length > 0;
  }

  function normalizeManifest(input, { validate = true } = {}) {
    const raw = parseManifest(input);
    const press = raw.press || raw.pressJson || raw.j || {};
    const paths = raw.paths || raw.assets || raw.ordinalPaths || press.ordinalPaths || press.paths || {};
    const record = raw.record || press.record || {};
    const payload = raw.payload || press.payload || {};
    const render = raw.render || press.render || {};
    const labelInput = raw.label || press.label || {};
    const profile = normalizeProfileName(pick(record.profile, record.recordProfile, raw.profile, raw.p, press.recordProfile, press.record_profile));
    const spiralMode = normalizeSpiralMode(pick(render.spiralMode, render.map, raw.spiralMode, raw.sm, raw.m, DEFAULT_SPIRAL_MODE));
    const labelStyle = normalizeLabelStyle(pick(labelInput.style, render.labelStyle, raw.labelStyle, raw.ls, DEFAULT_LABEL_STYLE));
    const geometry = profileGeometry(profile, pick(raw.geometry, record.geometry, render.geometry, raw.g, {}));
    const width = int(pick(raw.width, raw.w, render.width, press.width), DEFAULT_SIZE);
    const height = int(pick(raw.height, raw.h, render.height, press.height), DEFAULT_SIZE);
    const compactLabel = Array.isArray(raw.l) ? raw.l : [];
    const label = {
      title: pick(labelInput.title, raw.title, press.title, press.headerTitle, compactLabel[0]),
      artist: pick(labelInput.artist, raw.artist, press.artist, press.headerArtist, compactLabel[1]),
      subtitle: pick(labelInput.subtitle, labelInput.credit, raw.subtitle, compactLabel[2]),
      side: pick(labelInput.side, raw.side, raw.s, compactLabel[3], "A"),
      duration: pick(labelInput.duration, raw.duration, press.durationText, compactLabel[4]),
      publisherYear: pick(labelInput.publisherYear, labelInput.year, raw.year, press.copyrightYear, compactLabel[5]),
      runoutText: pick(labelInput.runoutText, labelInput.ordinalText, raw.runoutText, raw.o, compactLabel[6]),
      rightText: pick(labelInput.rightText, raw.rightText, compactLabel[7]),
      leftText: pick(labelInput.leftText, raw.leftText, compactLabel[8]),
      ordinalNumber: pick(labelInput.ordinalNumber, labelInput.ordinal, raw.ordinalNumber, raw.on),
      satoshi: pick(labelInput.satoshi, raw.satoshi, raw.sat),
      block: pick(labelInput.block, raw.block, raw.bn),
      minedBy: pick(labelInput.minedBy, raw.minedBy, raw.mb),
      background: pick(labelInput.background, labelInput.bg, raw.labelBg, raw.lb, DEFAULT_LABEL),
      textColor: pick(labelInput.textColor, labelInput.fg, raw.textColor, raw.tc, DEFAULT_TEXT),
      sideColor: pick(labelInput.sideColor, raw.sideColor, raw.sc, "#ff2c2c"),
      artworkOpacity: pick(labelInput.artworkOpacity, raw.labelArtworkOpacity, raw.lao, 0.4),
      radius: pick(labelInput.radius, raw.labelRadius, raw.lr, geometry.labelRadius),
    };

    const manifest = {
      version: pick(raw.version, raw.v, 1),
      width,
      height,
      profile,
      spiralMode,
      labelStyle,
      geometry,
      backgroundColor: pick(render.backgroundColor, raw.backgroundColor, raw.bg, DEFAULT_BG),
      recordColor: pick(render.recordColor, raw.recordColor, raw.fg, raw.rc, DEFAULT_RECORD),
      labelColor: pick(render.labelColor, raw.labelColor, raw.lb, DEFAULT_LABEL),
      textColor: pick(render.textColor, raw.textColor, raw.tc, DEFAULT_TEXT),
      artworkOpacity: pick(render.artworkOpacity, raw.artworkOpacity, raw.ao, 0.45),
      overlayOpacity: pick(render.overlayOpacity, raw.overlayOpacity, raw.oo, 0.35),
      bValue: pick(render.bValue, raw.bValue, raw.b, press.bValue, press.spiral?.bValue),
      fit: pick(render.fit, raw.fit, !hasOwn(raw, "b") && !hasOwn(raw, "bValue")),
      cropScanlines: pick(payload.cropScanlines, raw.cropScanlines, raw.cs, false),
      payload: {
        byteLength: pick(payload.byteLength, payload.streamByteLength, raw.byteLength, raw.bl, press.streamByteLength),
        pixelCount: pick(payload.pixelCount, raw.pixelCount, raw.pc),
        ignoreTransparent: pick(payload.ignoreTransparent, raw.ignoreTransparent, true),
      },
      assets: {
        rgbBlock: normalizeContentPath(pick(paths.rgbBlock, paths.rgb, paths.track, raw.rgbBlock, raw.rgb, raw.t, raw.r)),
        artwork: normalizeContentPath(pick(paths.artwork, paths.cover, raw.artwork, raw.a)),
        labelArtwork: normalizeContentPath(pick(paths.labelArtwork, paths.label, paths.mark, raw.labelArtwork, raw.la)),
        overlay: normalizeContentPath(pick(paths.overlay, raw.overlay, raw.ov)),
      },
      label,
      sleeve: {
        enabled: !!pick(render.sleeve, raw.sleeve, raw.sl, false),
      },
    };
    if (validate) validateManifest(manifest, { throwOnError: true });
    return manifest;
  }

  function compactManifest(input) {
    const manifest = normalizeManifest(input);
    const compact = {
      v: manifest.version,
      p: manifest.profile,
      r: manifest.assets.rgbBlock,
    };
    if (manifest.spiralMode !== DEFAULT_SPIRAL_MODE) compact.sm = manifest.spiralMode;
    if (manifest.labelStyle !== DEFAULT_LABEL_STYLE) compact.ls = manifest.labelStyle;
    if (manifest.width !== DEFAULT_SIZE) compact.w = manifest.width;
    if (manifest.height !== DEFAULT_SIZE) compact.h = manifest.height;
    if (manifest.assets.artwork) compact.a = manifest.assets.artwork;
    if (manifest.assets.labelArtwork) compact.la = manifest.assets.labelArtwork;
    if (manifest.assets.overlay) compact.ov = manifest.assets.overlay;
    if (manifest.backgroundColor !== DEFAULT_BG) compact.bg = manifest.backgroundColor;
    if (manifest.recordColor !== DEFAULT_RECORD) compact.fg = manifest.recordColor;
    if (manifest.label.background !== DEFAULT_LABEL) compact.lb = manifest.label.background;
    if (manifest.label.textColor !== DEFAULT_TEXT) compact.tc = manifest.label.textColor;
    if (manifest.label.sideColor !== "#ff2c2c") compact.sc = manifest.label.sideColor;
    if (Number(manifest.artworkOpacity) !== 0.45) compact.ao = Number(manifest.artworkOpacity);
    if (Number(manifest.overlayOpacity) !== 0.35) compact.oo = Number(manifest.overlayOpacity);
    if (Number(manifest.label.artworkOpacity) !== 0.4) compact.lao = Number(manifest.label.artworkOpacity);
    if (Number(manifest.label.radius) !== Number(manifest.geometry.labelRadius)) compact.lr = Number(manifest.label.radius);
    if (manifest.cropScanlines) compact.cs = true;
    if (manifest.bValue) compact.b = Number(manifest.bValue);
    if (manifest.payload.byteLength) compact.bl = Number(manifest.payload.byteLength);
    if (manifest.payload.pixelCount) compact.pc = Number(manifest.payload.pixelCount);
    if (manifest.label.ordinalNumber) compact.on = manifest.label.ordinalNumber;
    if (manifest.label.satoshi) compact.sat = manifest.label.satoshi;
    if (manifest.label.block) compact.bn = manifest.label.block;
    if (manifest.label.minedBy) compact.mb = manifest.label.minedBy;
    const g = geometryOverrides(manifest);
    if (hasKeys(g)) compact.g = g;
    compact.l = [
      manifest.label.title || "",
      manifest.label.artist || "",
      manifest.label.subtitle || "",
      manifest.label.side || "",
      manifest.label.duration || "",
      manifest.label.publisherYear || "",
      manifest.label.runoutText || "",
      manifest.label.rightText || "",
      manifest.label.leftText || "",
    ];
    while (compact.l.length && compact.l[compact.l.length - 1] === "") compact.l.pop();
    return compact;
  }

  async function loadManifest(value, options = {}) {
    if (typeof value !== "string") return normalizeManifest(value);
    const trimmed = value.trim();
    if (trimmed.startsWith("{")) return normalizeManifest(trimmed);
    const response = await fetch(ordinalPath(trimmed, options.baseUrl), { cache: "force-cache" });
    if (!response.ok) throw new Error(`Failed to load Bitneedle ordinal JSON: HTTP ${response.status}`);
    return normalizeManifest(await response.json());
  }

  async function renderRecord(manifestInput, {
    canvas,
    baseUrl = "",
    mirrorFallback = true,
  } = {}) {
    const manifest = await loadManifest(manifestInput, { baseUrl });
    const targetCanvas = canvas || makeCanvas(manifest.width, manifest.height).canvas;
    targetCanvas.width = manifest.width;
    targetCanvas.height = manifest.height;
    const context = targetCanvas.getContext("2d", { willReadFrequently: true });
    if (!context) throw new Error("Canvas 2D is unavailable.");
    const masterLabel = manifest.labelStyle === "master";

    const [rgbImage, artwork, labelArtwork, overlay] = await Promise.all([
      loadImage(manifest.assets.rgbBlock, { baseUrl, mirrorFallback }),
      loadImage(manifest.assets.artwork, { baseUrl, mirrorFallback }),
      loadImage(manifest.assets.labelArtwork || (masterLabel ? "" : manifest.assets.artwork), { baseUrl, mirrorFallback }),
      loadImage(manifest.assets.overlay, { baseUrl, mirrorFallback }),
    ]);

    const rgbImageData = imageToImageData(rgbImage, { cropScanlines: manifest.cropScanlines });
    const trackPixels = readRgbBlockPixels(rgbImageData, manifest.payload);
    const trackPixelCount = Math.floor(trackPixels.length / 4);
    const bFit = manifest.bValue
      ? { bValue: Number(manifest.bValue), count: null }
      : fitBValue(trackPixelCount, {
        width: manifest.width,
        height: manifest.height,
        geometry: manifest.geometry,
      });
    const bValue = Number(bFit.bValue);
    const spiralIndices = buildPayloadSpiralIndices({
      width: manifest.width,
      height: manifest.height,
      bValue,
      geometry: manifest.geometry,
    });

    context.clearRect(0, 0, manifest.width, manifest.height);
    context.fillStyle = masterLabel ? manifest.label.background || manifest.labelColor : manifest.backgroundColor;
    context.fillRect(0, 0, manifest.width, manifest.height);

    const cx = manifest.width / 2;
    const cy = manifest.height / 2;
    drawCircle(context, cx, cy, manifest.geometry.outerRadius, manifest.recordColor);

    if (artwork && !masterLabel) {
      context.save();
      context.beginPath();
      context.arc(cx, cy, manifest.geometry.outerRadius, 0, Math.PI * 2);
      context.clip();
      context.globalCompositeOperation = "screen";
      context.globalAlpha = clamp(manifest.artworkOpacity, 0, 1, 0.45);
      drawCenteredImage(context, artwork, cx - manifest.geometry.outerRadius, cy - manifest.geometry.outerRadius, manifest.geometry.outerRadius * 2, manifest.geometry.outerRadius * 2);
      context.restore();
    }

    const image = context.getImageData(0, 0, manifest.width, manifest.height);
    const data = image.data;
    const max = Math.min(trackPixelCount, spiralIndices.length);
    for (let i = 0; i < max; i += 1) {
      const pixelIndex = spiralIndices[i] * 4;
      const source = i * 4;
      data[pixelIndex] = trackPixels[source];
      data[pixelIndex + 1] = trackPixels[source + 1];
      data[pixelIndex + 2] = trackPixels[source + 2];
      data[pixelIndex + 3] = trackPixels[source + 3] || 255;
    }
    context.putImageData(image, 0, 0);

    if (masterLabel) {
      drawMasterLabel(context, manifest, { artwork, labelArtwork });
    } else {
      drawLabel(context, manifest, { labelArtwork });
    }

    if (overlay) {
      context.save();
      context.globalAlpha = clamp(manifest.overlayOpacity, 0, 1, 0.35);
      context.globalCompositeOperation = "color-dodge";
      drawCenteredImage(context, overlay, 0, 0, manifest.width, manifest.height);
      context.restore();
    }

    return {
      canvas: targetCanvas,
      context,
      manifest,
      stats: {
        bValue,
        rgbBlockWidth: rgbImageData.width,
        rgbBlockHeight: rgbImageData.height,
        trackPixelCount,
        spiralPixelCount: spiralIndices.length,
        pixelsWritten: max,
        overflowPixels: Math.max(0, trackPixelCount - spiralIndices.length),
        unusedSpiralPixels: Math.max(0, spiralIndices.length - trackPixelCount),
      },
    };
  }

  function canvasToPngBlob(canvas) {
    if (!canvas) return Promise.reject(new Error("A rendered canvas is required for PNG export."));
    if (canvas.toBlob) {
      return new Promise((resolve, reject) => {
        try {
          canvas.toBlob((blob) => {
            if (blob) resolve(blob);
            else reject(new Error("Browser failed to encode the canvas as PNG."));
          }, "image/png");
        } catch (error) {
          reject(error);
        }
      });
    }
    const dataUrl = canvas.toDataURL("image/png");
    const [header, data] = dataUrl.split(",");
    const mime = /data:([^;]+)/.exec(header)?.[1] || "image/png";
    const binary = atob(data);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
    return Promise.resolve(new Blob([bytes], { type: mime }));
  }

  function pngFilename(manifest) {
    const text = String(manifest?.label?.title || "bitneedle-record")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "");
    return `${text || "bitneedle-record"}.png`;
  }

  async function downloadPng(target, filename) {
    const canvas = target?.canvas || target;
    const manifest = target?.manifest;
    const blob = await canvasToPngBlob(canvas);
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = filename || pngFilename(manifest);
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    return blob;
  }

  async function bootstrap({
    manifest,
    manifestElementId = "bitneedle-ordinal-record",
    canvasId = "bitneedle-record",
    downloadId = "bitneedle-download",
    downloadFilename,
    imageId,
    baseUrl = "",
  } = {}) {
    let source = manifest;
    if (!source) {
      const element = document.getElementById(manifestElementId);
      if (!element) throw new Error(`Missing Bitneedle ordinal manifest element: #${manifestElementId}`);
      source = element.textContent || "";
    }
    const canvas = document.getElementById(canvasId) || makeCanvas().canvas;
    if (!canvas.parentNode) document.body.appendChild(canvas);
    const result = await renderRecord(source, { canvas, baseUrl });
    if (imageId) {
      const image = document.getElementById(imageId);
      if (image) image.src = result.canvas.toDataURL("image/png");
    }
    if (downloadId) {
      const download = document.getElementById(downloadId);
      if (download) {
        download.removeAttribute("disabled");
        download.addEventListener("click", (event) => {
          event.preventDefault();
          downloadPng(result, downloadFilename).catch((error) => {
            download.setAttribute("data-error", error.message || String(error));
            globalScope.dispatchEvent?.(new CustomEvent("bitneedle:ordinal-error", { detail: error }));
          });
        });
      }
    }
    globalScope.dispatchEvent?.(new CustomEvent("bitneedle:ordinal-rendered", { detail: result.stats }));
    return result;
  }

  globalScope.BitneedleOrdinal = Object.freeze({
    COS_Q24,
    PROFILE_GEOMETRY,
    buildPayloadSpiralIndices,
    bootstrap,
    canvasToPngBlob,
    compactManifest,
    downloadPng,
    fitBValue,
    loadImage,
    loadManifest,
    normalizeContentPath,
    normalizeManifest,
    ordinalPath,
    parseManifest,
    renderRecord,
    traceRecordSpiral,
    unpackToneFieldCells,
    validateManifest,
  });
})(globalThis);
