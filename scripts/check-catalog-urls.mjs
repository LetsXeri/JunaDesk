import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const catalog = JSON.parse(await readFile(new URL("../catalog.json", import.meta.url), "utf8"));
assert.equal(catalog.version, 1);
assert.ok(catalog.entries.length > 0, "The catalog is empty");

const ids = new Set();
for (const entry of catalog.entries) {
  assert.match(entry.id, /^[a-z0-9-]+$/);
  assert.ok(!ids.has(entry.id), `Duplicate catalog ID: ${entry.id}`);
  ids.add(entry.id);
  assert.equal(entry.sourceUrl, `https://motionbgs.com/${entry.id}`);
  assert.match(entry.previewUrl, /^https:\/\/motionbgs\.com\/i\/[^?#]+\.jpg$/);
  assert.deepEqual(entry.variants.map(({ height }) => height).sort((a, b) => a - b), [1080, 2160]);
  for (const { sizeMb, url } of entry.variants) {
    assert.ok(sizeMb > 0 && sizeMb <= 128);
    assert.match(url, /^https:\/\/motionbgs\.com\/media\/[^?#]+\.mp4$/);
  }
}
if (process.argv.includes("--offline")) {
  console.log(`Katalogstruktur für ${catalog.entries.length} Einträge geprüft.`);
  process.exit(0);
}

const checks = catalog.entries.flatMap((entry) => [
  { url: entry.sourceUrl, label: entry.title, type: "text/html" },
  { url: entry.previewUrl, label: `${entry.title} preview`, type: "image/jpeg" },
  ...entry.variants.map(({ height, url }) => ({
    url, label: `${entry.title} ${height}p`, type: "video/mp4",
  })),
]);

async function check({ url, label, type }) {
  const response = await fetch(url, {
    headers: { Range: "bytes=0-31" },
    redirect: "error",
    signal: AbortSignal.timeout(15_000),
  });
  const reader = response.body?.getReader();
  try {
    assert.ok(response.ok, `HTTP ${response.status}`);
    assert.equal(response.headers.get("content-type")?.split(";")[0], type);
    assert.ok(reader, "Empty response");
    const prefix = Buffer.alloc(8);
    let offset = 0;
    while (offset < prefix.length) {
      const { done, value } = await reader.read();
      assert.ok(!done, "Response is too short");
      const length = Math.min(value.length, prefix.length - offset);
      prefix.set(value.subarray(0, length), offset);
      offset += length;
    }
    if (type === "video/mp4") assert.equal(prefix.toString("ascii", 4), "ftyp", "Invalid MP4 header");
    if (type === "image/jpeg") assert.equal(prefix.readUInt16BE(), 0xffd8, "Invalid JPEG header");
    console.log(`OK ${label}`);
  } finally {
    await reader?.cancel().catch(() => {});
  }
}

for (let i = 0; i < checks.length; i += 4) {
  await Promise.all(checks.slice(i, i + 4).map(async (target) => {
    try {
      await check(target);
    } catch (error) {
      console.error(`FAIL ${target.label} (${target.url}): ${error.cause?.message ?? error.message}`);
      process.exitCode = 1;
    }
  }));
}
