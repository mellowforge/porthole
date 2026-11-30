import { createHash, createPublicKey, verify } from "node:crypto";
import { createReadStream, readFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";

const releaseBase = "https://github.com/mellowforge/porthole/releases";
const commentPrefix = "trusted comment: ";
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function decodeBase64(text) {
  const bytes = Buffer.from(text, "base64");
  if (!text || bytes.toString("base64") !== text) {
    throw new Error("Invalid base64 in updater signing material.");
  }
  return bytes;
}

function decodeTauriText(text) {
  const bytes = decodeBase64(text);
  try {
    return utf8.decode(bytes);
  } catch {
    throw new Error("Invalid UTF-8 in updater signing material.");
  }
}

function readPublicKey(encodedKey) {
  const [, keyData] = decodeTauriText(encodedKey).split(/\r?\n/);
  const key = decodeBase64(keyData ?? "");
  if (key.length !== 42 || !["Ed", "ED"].includes(key.subarray(0, 2).toString())) {
    throw new Error("Invalid Tauri updater public key.");
  }
  return key;
}

// Tauri's signer emits a prehashed Minisign signature. Verify both its archive
// signature and its trusted comment against the key actually embedded in the build.
async function verifyArchive(archive, signatureText, key, version) {
  const [, signatureData, comment, globalData] =
    decodeTauriText(signatureText).split(/\r?\n/);
  const signature = decodeBase64(signatureData ?? "");
  const globalSignature = decodeBase64(globalData ?? "");
  if (
    signature.length !== 74 ||
    signature.subarray(0, 2).toString() !== "ED" ||
    !signature.subarray(2, 10).equals(key.subarray(2, 10)) ||
    globalSignature.length !== 64 ||
    !comment?.startsWith(commentPrefix)
  ) {
    throw new Error("Updater signature does not match the embedded public key or is invalid.");
  }

  const publicKey = createPublicKey({
    key: { kty: "OKP", crv: "Ed25519", x: key.subarray(10).toString("base64url") },
    format: "jwk",
  });
  const hash = createHash("blake2b512");
  for await (const chunk of createReadStream(archive)) hash.update(chunk);

  const trustedComment = comment.slice(commentPrefix.length);
  const archiveSignature = signature.subarray(10);
  const signedComment = Buffer.concat([archiveSignature, Buffer.from(trustedComment)]);
  if (
    !verify(null, hash.digest(), publicKey, archiveSignature) ||
    !verify(null, signedComment, publicKey, globalSignature)
  ) {
    throw new Error("Updater archive signature verification failed.");
  }
  const signedVersion = trustedComment.split("\t").find((field) => field.startsWith("version:"));
  if (signedVersion !== `version:${version}`) {
    throw new Error("Updater signature does not bind the release version.");
  }
}

const [command, ...args] = process.argv.slice(2);
try {
  if (command === "overlay") {
    const [keyPath, output] = args;
    const pubkey = readFileSync(keyPath, "utf8").trim();
    readPublicKey(pubkey);
    writeFileSync(output, JSON.stringify({
      plugins: {
        updater: {
          pubkey,
          endpoints: [`${releaseBase}/latest/download/latest.json`],
          requireSignedVersion: true,
        },
      },
    }));
  } else if (command === "manifest") {
    const [overlay, archive, version, output] = args;
    const { plugins: { updater: { pubkey } } } = JSON.parse(readFileSync(overlay, "utf8"));
    const signature = readFileSync(`${archive}.sig`, "utf8").trim();
    await verifyArchive(archive, signature, readPublicKey(pubkey), version);
    const platform = {
      signature,
      url: `${releaseBase}/download/v${version}/${encodeURIComponent(basename(archive))}`,
    };
    const manifest = { version, platforms: { "macos-universal": platform } };
    writeFileSync(output, JSON.stringify(manifest, null, 2) + "\n");
  } else {
    throw new Error("Unknown release updater command.");
  }
} catch (error) {
  console.error(`error: ${error.message}`);
  process.exitCode = 1;
}
