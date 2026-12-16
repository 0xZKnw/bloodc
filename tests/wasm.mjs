import assert from "node:assert/strict";

async function names(path) {
  return (await Bun.file(path).text()).trim().split("\n");
}
const all = await names("tests/hex.exports");
const audio = await names("tests/hex.audio.exports");
const studio = all.filter(name => !audio.includes(name));
assert.equal(studio.length, 218);
assert.equal(audio.length, 37);

for (const [name, functions] of [["studio", studio], ["annotate-sfx", audio]]) {
  const bytes = await Bun.file("target/" + name + ".wasm").arrayBuffer();
  const {module, instance} = await WebAssembly.instantiate(bytes);
  assert.deepEqual(WebAssembly.Module.imports(module), []);
  const e = instance.exports;
  assert.deepEqual(Object.keys(e).sort(), [...functions, "memory", "blood_alloc", "blood_free"].sort());
  const size = 16384;
  assert.equal(e.blood_alloc(size, 3), 0);
  const p = e.blood_alloc(size, 16);
  assert.ok(p && p % 16 === 0);
  if (name === "studio") {
    for (const platform of ["linux", "windows", "darwin"]) {
      const text = new TextEncoder().encode(platform);
      new Uint8Array(e.memory.buffer, p, text.length).set(text);
      for (let tab = -1; tab <= 33; tab++) {
        const expected = tab < 0 ? (platform === "darwin" ? 1 : 2) : (tab < 32 ? 2 ** tab : 0);
        assert.equal(e.hex_picker_tab(p, text.length, tab) >>> 0, expected);
      }
    }
    assert.equal(e.hex_picker_tab(p, size, 0), 1);
    assert.equal(e.hex_picker_tab(p + 1, size, 0), -1);
    assert.equal(e.hex_picker_tab(p, -1, 0), -1);
    e.blood_free(p, size - 1);
    assert.equal(e.hex_picker_tab(p, 1, 0), 1);
    new Uint8Array(e.memory.buffer, p, 96).fill(0);
    assert.equal(e.hex_gesture_highlight(p, 12, 1, 1), 1);
    assert.equal(e.hex_gesture_highlight(p, 12, 1, 1), -1);
  } else {
    assert.equal(e.hex_sound_init(p, 128, 48000), 23);
    assert.equal(e.hex_sound_send(p, 128), 39);
    assert.deepEqual([...new Float64Array(e.memory.buffer, p + 23 * 8, 7)],
      [7, 0, 0, 0.3626, 1.18, -0.3, 0.36]);
    assert.equal(e.hex_sfx_render(p, 256, 48000, 0, 1, 0.25), 0);
    const samples = new Float32Array(e.memory.buffer, p, 256);
    assert.ok(samples.every(Number.isFinite));
    // First four samples from the upstream annotate-sfx module.
    const reference = [0, -0.002266366733238101, 0.0037244646809995174, 0.011548900976777077];
    reference.forEach((x, i) => assert.ok(Math.abs(samples[i] - x) < 1e-7));
  }
  e.blood_free(p, size);
  if (name === "studio") assert.equal(e.hex_picker_tab(p, 1, 0), -1);
  e.blood_free(p, size);
  console.log("PASS", name, functions.length, "application exports");
}
