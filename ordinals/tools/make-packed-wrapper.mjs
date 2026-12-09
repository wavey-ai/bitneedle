#!/usr/bin/env node
// Generates a minimal recursive Bitcoin Ordinal HTML wrapper (~250 bytes)
// that boots the shared bitneedle-packed-runtime.js inscription.
import { readFileSync } from "node:fs";

function usage() {
  console.error(
    "usage: node ordinals/tools/make-packed-wrapper.mjs --runtime <id> --base <id> --packed <id> --mask <id> [--title <t>] [--artist <a>] [--sig <id>]"
  );
  process.exit(2);
}

function norm(v) {
  const s = String(v || "").trim();
  return /^[0-9a-f]{64}i\d+$/i.test(s) ? `/content/${s}` : s;
}

const args = process.argv.slice(2);
const opts = {};
for (let i = 0; i < args.length; i += 2) {
  const k = args[i];
  const v = args[i + 1];
  if (!k?.startsWith("--") || v === undefined) usage();
  opts[k.slice(2)] = v;
}

if (!opts.runtime || !opts.base || !opts.packed || !opts.mask) usage();

const cfg = {
  v: 1,
  ...(opts.title ? { t: opts.title } : {}),
  ...(opts.artist ? { a: opts.artist } : {}),
  b: norm(opts.base),
  p: norm(opts.packed),
  m: norm(opts.mask),
  ...(opts.sig ? { sig: norm(opts.sig) } : {}),
};

const json = JSON.stringify(cfg).replace(/</g, "\\u003c");
const html = `<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><script id=bn type=application/json>${json}</script><script src="${norm(opts.runtime)}"></script>\n`;
process.stdout.write(html);
