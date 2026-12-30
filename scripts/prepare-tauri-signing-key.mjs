// Normalize and validate TAURI_SIGNING_PRIVATE_KEY for GitHub Actions release builds.
//
// `tauri signer generate -w ~/.tauri/copet.key` writes a 348-byte base64 file
// with no trailing newline. Copying `cat ~/.tauri/copet.key` from macOS zsh
// often captures zsh's end-of-line `%` indicator (ASCII 37 at offset 348) or
// trailing newlines/whitespace, which `@tauri-apps/cli`'s strict base64
// decoder rejects during `tauri build`.
import crypto from "node:crypto";
import { appendFileSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const PKCS8_ED25519_SEED_PREFIX = Buffer.from(
  "302e020100300506032b657004220420",
  "hex",
);

const MISSING_KEY_MESSAGE =
  "TAURI_SIGNING_PRIVATE_KEY repository secret is not configured. Upload ~/.tauri/copet.key to GitHub Actions Secrets before running a release.";

export function normalizeTauriSigningPrivateKey(rawValue) {
  let candidate = typeof rawValue === "string" ? rawValue.trim() : "";
  if (
    (candidate.startsWith('"') && candidate.endsWith('"')) ||
    (candidate.startsWith("'") && candidate.endsWith("'"))
  ) {
    candidate = candidate.slice(1, -1).trim();
  }

  if (!candidate) {
    throw new Error(MISSING_KEY_MESSAGE);
  }

  // Support raw un-encoded 2-line minisign secret key files in case the decoded
  // text was pasted instead of the base64 wrapper expected by Tauri CLI.
  if (candidate.startsWith("untrusted comment:")) {
    const lines = candidate
      .replace(/\r\n/gu, "\n")
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    if (lines.length < 2) {
      throw new Error(
        "TAURI_SIGNING_PRIVATE_KEY appears to be an incomplete minisign key (missing key payload line).",
      );
    }
    lines[lines.length - 1] = lines[lines.length - 1].replace(/%+$/u, "");
    return Buffer.from(`${lines.join("\n")}\n`, "utf8").toString("base64");
  }

  // Remove line-wrapping/trailing whitespace first, then strip any trailing `%`
  // appended by zsh PROMPT_SP when `cat ~/.tauri/copet.key` lacks a final `\n`.
  let compact = candidate.replace(/[\r\n\t ]+/gu, "").replace(/%+$/u, "");
  if (!compact) {
    throw new Error(MISSING_KEY_MESSAGE);
  }

  if (/^[A-Za-z0-9+/]+$/u.test(compact) && compact.length % 4 !== 0) {
    if (compact.length % 4 === 1) {
      throw new Error(
        `TAURI_SIGNING_PRIVATE_KEY has invalid base64 length (${compact.length}). Re-copy ~/.tauri/copet.key without truncation.`,
      );
    }
    compact = compact.padEnd(compact.length + (4 - (compact.length % 4)), "=");
  }

  if (
    compact.length % 4 !== 0 ||
    !/^[A-Za-z0-9+/]+={0,2}$/u.test(compact)
  ) {
    const badIndex = compact.search(/[^A-Za-z0-9+/=]/u);
    const detail =
      badIndex >= 0
        ? `invalid character code ${compact.charCodeAt(badIndex)} at offset ${badIndex}`
        : `invalid base64 padding or length (${compact.length})`;
    throw new Error(
      `TAURI_SIGNING_PRIVATE_KEY is not valid base64 (${detail}). Re-upload ~/.tauri/copet.key (for example: pbcopy < ~/.tauri/copet.key).`,
    );
  }

  return compact;
}

export function parseMinisignPublicKey(pubkeyBase64) {
  const clean = typeof pubkeyBase64 === "string" ? pubkeyBase64.trim() : "";
  if (!clean) {
    throw new Error("plugins.updater.pubkey in tauri.conf.json is empty.");
  }

  const decoded = Buffer.from(clean, "base64").toString("utf8");
  const lines = decoded
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter(Boolean);
  if (lines.length < 2 || !lines[0].startsWith("untrusted comment:")) {
    throw new Error(
      "plugins.updater.pubkey in tauri.conf.json is not a valid base64-encoded minisign public key.",
    );
  }

  const raw = Buffer.from(lines[1], "base64");
  if (raw.length !== 42 || raw.subarray(0, 2).toString("ascii") !== "Ed") {
    throw new Error(
      `plugins.updater.pubkey payload has unexpected format (expected 42-byte Ed public key, got ${raw.length} bytes).`,
    );
  }

  const keynum = Buffer.from(raw.subarray(2, 10));
  const publicKey = Buffer.from(raw.subarray(10, 42));
  const keyIdHex = Buffer.from(keynum).reverse().toString("hex").toUpperCase();
  return { keyIdHex, keynum, publicKey };
}

export function validateTauriSigningPrivateKey(
  normalizedKey,
  { password = "", expectedPubkeyBase64 } = {},
) {
  const decoded = Buffer.from(normalizedKey, "base64").toString("utf8");
  const lines = decoded
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter(Boolean);

  if (lines.length < 2 || !lines[0].startsWith("untrusted comment:")) {
    throw new Error(
      "TAURI_SIGNING_PRIVATE_KEY did not decode to a minisign key file. Make sure you uploaded ~/.tauri/copet.key.",
    );
  }

  const box = Buffer.from(lines[1], "base64");
  if (lines[0].includes("minisign public key") || box.length === 42) {
    throw new Error(
      "TAURI_SIGNING_PRIVATE_KEY contains a minisign public key (.pub) instead of the private key (.key).",
    );
  }

  if (box.length !== 158 || box.subarray(0, 2).toString("ascii") !== "Ed") {
    throw new Error(
      `TAURI_SIGNING_PRIVATE_KEY payload has unexpected format (expected 158-byte Ed minisign secret key, got ${box.length} bytes).`,
    );
  }

  const kdfAlg = box.subarray(2, 4).toString("ascii");
  const chkAlg = box.subarray(4, 6).toString("ascii");
  if (chkAlg !== "B2") {
    throw new Error(
      `Unsupported minisign checksum algorithm in TAURI_SIGNING_PRIVATE_KEY: ${JSON.stringify(chkAlg)}.`,
    );
  }

  const encrypted = box.subarray(54, 158);
  let plain;
  if (kdfAlg === "Sc") {
    const salt = box.subarray(6, 38);
    const ops = Number(box.readBigUInt64LE(38));
    const mem = Number(box.readBigUInt64LE(46));
    const n = ops / 32;
    if (!Number.isInteger(n) || n < 2 || (n & (n - 1)) !== 0) {
      throw new Error(
        `Invalid scrypt work factor in TAURI_SIGNING_PRIVATE_KEY (opslimit=${ops}).`,
      );
    }
    const stream = crypto.scryptSync(
      Buffer.from(password, "utf8"),
      salt,
      encrypted.length,
      {
        N: n,
        r: 8,
        p: 1,
        maxmem: Math.max(mem * 2, 64 * 1024 * 1024),
      },
    );
    plain = Buffer.alloc(encrypted.length);
    for (let i = 0; i < encrypted.length; i += 1) {
      plain[i] = encrypted[i] ^ stream[i];
    }
  } else if (kdfAlg === "\0\0") {
    plain = Buffer.from(encrypted);
  } else {
    throw new Error(
      `Unsupported minisign KDF algorithm in TAURI_SIGNING_PRIVATE_KEY: ${JSON.stringify(kdfAlg)}.`,
    );
  }

  const keynum = Buffer.from(plain.subarray(0, 8));
  const seed = plain.subarray(8, 40);
  const embeddedPub = plain.subarray(40, 72);

  const privateKeyObj = crypto.createPrivateKey({
    key: Buffer.concat([PKCS8_ED25519_SEED_PREFIX, seed]),
    format: "der",
    type: "pkcs8",
  });
  const spkiDer = crypto
    .createPublicKey(privateKeyObj)
    .export({ format: "der", type: "spki" });
  const derivedPub = spkiDer.subarray(spkiDer.length - 32);

  if (!derivedPub.equals(embeddedPub)) {
    if (!password) {
      throw new Error(
        "Failed to decrypt TAURI_SIGNING_PRIVATE_KEY with an empty password. Set TAURI_SIGNING_PRIVATE_KEY_PASSWORD in GitHub Actions Secrets to match the key password.",
      );
    }
    throw new Error(
      "Failed to decrypt TAURI_SIGNING_PRIVATE_KEY: TAURI_SIGNING_PRIVATE_KEY_PASSWORD is incorrect.",
    );
  }

  const keyIdHex = Buffer.from(keynum).reverse().toString("hex").toUpperCase();

  if (expectedPubkeyBase64) {
    const expected = parseMinisignPublicKey(expectedPubkeyBase64);
    if (
      !keynum.equals(expected.keynum) ||
      !embeddedPub.equals(expected.publicKey)
    ) {
      throw new Error(
        `TAURI_SIGNING_PRIVATE_KEY (key ID ${keyIdHex}) does not match plugins.updater.pubkey in src-tauri/tauri.conf.json (key ID ${expected.keyIdHex}).`,
      );
    }
  }

  return { normalizedKey, keyIdHex };
}

function parseCliArgs(argv) {
  const defaultTauriConf = fileURLToPath(
    new URL("../src-tauri/tauri.conf.json", import.meta.url),
  );
  let writeGithubEnv = false;
  let tauriConfPath = defaultTauriConf;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--write-github-env") {
      writeGithubEnv = true;
    } else if (arg === "--tauri-conf") {
      const next = argv[i + 1];
      if (!next) {
        throw new Error("--tauri-conf requires a path argument.");
      }
      tauriConfPath = resolve(next);
      i += 1;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return { writeGithubEnv, tauriConfPath };
}

function main() {
  const { writeGithubEnv, tauriConfPath } = parseCliArgs(
    process.argv.slice(2),
  );
  const rawKey = process.env.TAURI_SIGNING_PRIVATE_KEY ?? "";
  const password = process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "";

  const normalizedKey = normalizeTauriSigningPrivateKey(rawKey);
  if (process.env.GITHUB_ACTIONS === "true" || writeGithubEnv) {
    // Register the normalized key with GitHub Actions' log masker in case
    // stripping trailing `%` or whitespace made it a substring of the stored secret.
    process.stdout.write(`::add-mask::${normalizedKey}\n`);
  }

  const tauriConf = JSON.parse(readFileSync(tauriConfPath, "utf8"));
  const expectedPubkeyBase64 = tauriConf?.plugins?.updater?.pubkey ?? "";

  const { keyIdHex } = validateTauriSigningPrivateKey(normalizedKey, {
    password,
    expectedPubkeyBase64,
  });

  if (writeGithubEnv) {
    const githubEnvPath = process.env.GITHUB_ENV;
    if (!githubEnvPath) {
      throw new Error(
        "GITHUB_ENV is not set; cannot export normalized TAURI_SIGNING_PRIVATE_KEY.",
      );
    }
    appendFileSync(
      githubEnvPath,
      `TAURI_SIGNING_PRIVATE_KEY=${normalizedKey}\n`,
      "utf8",
    );
  }

  console.log(`Verified Tauri updater signing key (key ID: ${keyIdHex}).`);
}

const isEntrypoint =
  Boolean(process.argv[1]) &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isEntrypoint) {
  try {
    main();
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (process.env.GITHUB_ACTIONS === "true") {
      console.error(`::error::${message}`);
    } else {
      console.error(`Error: ${message}`);
    }
    process.exit(1);
  }
}
