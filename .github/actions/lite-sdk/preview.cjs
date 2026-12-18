// CI orchestration only. The Rust CLI and its integration suites own all SDK
// capture, comparison, offline installation and firmware validation.
const assert = require('node:assert/strict')
const { execFileSync } = require('node:child_process')
const fs = require('node:fs')
const { createHash } = require('node:crypto')
const { join, resolve } = require('node:path')
const env = process.env
const windows = process.platform === 'win32'
const executable = name => resolve('.codecraft/cargo/release', name + (windows ? '.exe' : ''))
const work = resolve(env.WORK)
const cli = executable('codecraft')
const pairs = join(work, 'pairs')
const kit = join(work, 'kit')
const out = join(work, 'out')
const sticky = 'reterminal-sticky--epd_hello'
const sha = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex')
const json = path => JSON.parse(fs.readFileSync(path, 'utf8'))
const host = windows ? 'Windows' : 'Linux'
const kits = [
  ['CodeCraft-Lite-' + host + '-x64.zip', kit, 33],
  ['CodeCraft-Lite-Sticky-Display-' + host + '-x64.zip', join(work, 'display'), 1]
]

function run(program, ...args) {
  const result = JSON.parse(execFileSync(program, args, {encoding: 'utf8', maxBuffer: 16777216}))
  assert.equal(result.ok, true)
  return result.data
}
function test(name, settings) {
  const entry = name === 'lite_matrix' ? 'watcher_full_and_lite_match' : 'signed_registry_offline_matrix'
  const program = executable(name)
  const tests = execFileSync(program, ['--ignored', '--list'], {encoding: 'utf8'})
  assert(tests.split(/\r?\n/).includes(entry + ': test'), 'Missing native test: ' + entry)
  execFileSync(program, ['--ignored', '--exact', entry, '--nocapture'], {
    env: {...env, ...settings}, stdio: 'inherit'
  })
}
function expected() {
  const cases = run(cli, 'lite', 'candidates').profiles
  assert.equal(cases.length, 33)
  for (const variant of ['dx', 'gx']) {
    const indicator = cases.filter(row => row.target === 'esp-idf/sensecap-indicator' && row.variant === variant)
    assert.deepEqual(indicator.map(row => row.example).sort(), ['button_backlight', 'display_color_bars', 'touch_read'])
  }
  const profiles = cases.map(row => [row.target.split('/')[1], row.variant, row.example].filter(Boolean).join('--'))
  assert.equal(new Set(profiles).size, 33)
  return {cases, profiles}
}
// Diagnostics are limited to this workflow's public Sticky fixture.
function diagnose(lab) {
  const app = join(lab, 'producer/.codecraft')
  const build = join(app, 'builds/reterminal-sticky/epd_hello')
  const log = join(app, 'logs/esp-idf_reterminal-sticky_epd_hello.log')
  if (fs.existsSync(log)) {
    for (const line of fs.readFileSync(log, 'utf8').split(/\r?\n/).slice(-75)) {
      if (!/token|credential|password|https?:\/\//i.test(line)) console.log('IDF>', line.slice(0, 600))
    }
  }
  const file = join(build, 'compile_commands.json')
  if (fs.existsSync(file)) {
    const item = json(file).find(entry => /main[\\/]main\.c$/.test(entry.file))
    if (item) {
      console.log('Compile edge', item.command.slice(0, 440), item.command.slice(-400))
      for (const word of item.command.split(/\s+/)) {
        if (/^(-specs=|@|-fmacro-prefix-map=)/.test(word)) console.log('Compiler input', word.slice(0, 350))
      }
    }
  }
  const object = join(build, 'esp-idf/main/CMakeFiles/__idf_main.dir/main.c.obj')
  if (fs.existsSync(object)) {
    const strings = execFileSync('xtensa-esp-elf-strings', [object], {encoding: 'utf8'})
    for (const line of strings.split(/\r?\n/)) {
      if (/^(?:[a-z]:[\\/]|\.|\/IDF)/i.test(line) && /(?:main|epd_hello|IDF_BUILD)/.test(line)) {
        console.log('Main object path', line.slice(0, 180))
      }
    }
  }
  if (fs.existsSync(join(build, 'build.ninja'))) {
    for (const target of ['epd_hello.elf', 'esp-idf/esp_system/ld/sections.ld']) {
      const cmd = execFileSync('ninja', ['-t', 'commands', '-s', target], {cwd: build, encoding: 'utf8'})
      console.log('Ninja edge', cmd.slice(0, 420), cmd.slice(-280))
    }
  }
}
function capture() {
  const {cases, profiles} = expected()
  const shard = Number(env.SHARD)
  assert(Number.isInteger(shard) && shard >= 0 && shard < 8)
  const probe = env.PROBE === 'true'
  for (let i = probe ? profiles.indexOf(sticky) : shard; i < cases.length; i += 8) {
    const row = cases[i]
    const lab = join(work, 'probe')
    try {
      test('lite_matrix', {
        CODECRAFT_LITE_TARGET: row.target, CODECRAFT_LITE_EXAMPLE: row.example,
        ...(probe ? {CODECRAFT_LITE_KEEP: lab} : {}),
        ...(row.variant ? {CODECRAFT_LITE_VARIANT: row.variant} : {})
      })
    } catch (error) {
      if (probe) diagnose(lab)
      throw error
    }
    const checkpoint = json(join(pairs, profiles[i], 'project/.codecraft/lite-matrix.json'))
    assert.equal(checkpoint.status, 'passed')
    assert.equal(checkpoint.cli_sha256, sha(cli))
    assert.notEqual(checkpoint.original, checkpoint.edited)
    if (probe) break
  }
}
function assemble() {
  const {profiles} = expected()
  assert.deepEqual(fs.readdirSync(pairs).sort(), profiles.sort())
  test('lite_matrix', {CODECRAFT_LITE_TARGET: 'all', CODECRAFT_LITE_KIT_OUTPUT: kit})
  const pin = sha(join(kit, 'kit.json'))
  const catalog = json(join(kit, 'kit.json'))
  assert.equal(catalog.cli_sha256, sha(cli))
  assert.deepEqual(Object.keys(catalog.profiles).sort(), profiles)
  for (const id of profiles) {
    const checkpoint = json(join(pairs, id, 'project/.codecraft/lite-matrix.json'))
    assert.equal(catalog.profiles[id].bin_sha256, checkpoint.original)
    assert.equal(catalog.profiles[id].manifest_sha256, checkpoint.manifest)
  }
  // The matrix retained a pristine kit. Its input was a disposable copy of
  // this run's per-shard artifacts, isolated from source and from the kit.
  fs.rmSync(pairs, {recursive: true})
  run(cli, 'lite', 'kit', 'select', '--kit', kit, '--sha256', pin, '--target',
    'esp-idf/reterminal-sticky', '--example', 'epd_hello', '--output', kits[1][1])
  fs.mkdirSync(out)
  for (const [name, dir, count] of kits) {
    const args = ['--kit', dir, '--sha256', sha(join(dir, 'kit.json'))]
    const checked = run(cli, 'lite', 'kit', 'check', ...args)
    assert.equal(checked.status, 'passed')
    assert.equal(checked.profile_count, count)
    const zip = join(out, name)
    const first = run(cli, 'lite', 'kit', 'zip', ...args, '--output', zip)
    const second = run(cli, 'lite', 'kit', 'zip', ...args, '--output', join(work, name))
    assert.equal(first.sha256, second.sha256)
    assert.equal(first.sha256, sha(zip))
    console.log(name, first.sha256, fs.statSync(zip).size)
  }
}
function verify() {
  const pin = sha(join(kit, 'kit.json'))
  test('lite_registry_matrix', {CODECRAFT_LITE_RELEASE_KIT: kit, CODECRAFT_LITE_RELEASE_SHA256: pin})
  for (const [name, dir, count] of kits) {
    const zip = join(out, name)
    const fresh = join(work, 'fresh' + count)
    const catalog = json(join(dir, 'kit.json'))
    const digest = sha(join(dir, 'kit.json'))
    fs.mkdirSync(fresh)
    if (windows) execFileSync(join(env.SystemRoot, 'System32/tar.exe'), ['-xf', zip, '-C', fresh])
    else execFileSync('unzip', ['-q', zip, '-d', fresh])
    const bundled = join(fresh, windows ? 'codecraft.exe' : 'codecraft')
    assert.equal(sha(bundled), sha(cli))
    assert.equal(sha(join(fresh, 'kit.json')), digest)
    const args = ['--kit', fresh, '--sha256', digest]
    const checked = run(bundled, 'lite', 'kit', 'check', ...args)
    assert.equal(checked.status, 'passed')
    assert.equal(checked.profile_count, count)
    // Include a path with spaces in the post-extraction consumer check.
    const app = join(work, 'Lite app ' + count)
    const ready = join(work, 'ready' + count)
    fs.cpSync(join(fresh, 'examples', sticky), app, {recursive: true})
    const installed = run(bundled, 'setup', '--project', app, '--auto', ...args)
    assert.equal(installed.backend, 'lite')
    assert.equal(installed.status, 'passed')
    assert.equal(installed.profile, sticky)
    assert.equal(run(bundled, 'verify-project', app).status, 'passed')
    const result = run(bundled, 'build-project', app, '--firmware', 'factory', '--output', ready)
    assert.equal(result.backend, 'lite')
    assert.equal(result.results.length, 1)
    assert.equal(result.results[0].status, 'passed')
    assert.equal(result.image.sha256, catalog.profiles[sticky].bin_sha256)
    assert.equal(result.firmware.status, 'passed')
    assert.equal(run(bundled, 'firmware', 'verify', '--root', app, ready).status, 'passed')
    console.log(name, 'verified factory', sha(join(ready, 'firmware.bin')))
  }
}

assert.equal(process.arch, 'x64')
assert(['linux', 'win32'].includes(process.platform))
assert.equal(work, resolve(windows ? 'D:/cc' : '/tmp/cc'))
assert.equal(resolve(env.CODECRAFT_LITE_KIT_INPUT), pairs)
switch (process.argv[2]) {
  case 'capture': capture(); break
  case 'assemble': assemble(); break
  case 'verify': verify(); break
  default: throw Error('Unknown phase')
}
