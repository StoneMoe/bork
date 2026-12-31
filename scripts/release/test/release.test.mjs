import test from 'node:test'
import assert from 'node:assert/strict'
import { generateKeyPairSync } from 'node:crypto'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { calendarVersion, checkBuild, directDownloads, keyHex, seal } from '../release.mjs'

test('按 UTC+8 切换发布日，跨年后日期无前导零', () => {
  const midnight = Date.parse('2026-12-31T16:00:00Z')
  assert.equal(calendarVersion([], midnight - 1), '2026.1231.1')
  const tags = ['v2026.1231.1']
  assert.equal(calendarVersion(tags, midnight - 1), '2026.1231.2')
  assert.equal(calendarVersion(tags, midnight), '2027.101.1')
})

test('同日按最大正式序号递增，旧任务不能覆盖更新的发布', () => {
  const start = Date.parse('2026-12-15T23:59:59+08:00')
  const tags = ['v2026.1215.9', 'v2026.1215.10', 'v2026.1215.22-rc.1', 'v1.0.0', 'demo']
  assert.equal(calendarVersion(tags, start), '2026.1215.11')
  assert.equal(calendarVersion(tags, start + 1000), '2026.1216.1')
  assert.throws(() => calendarVersion([...tags, 'v2026.1216.1'], start), /已有更晚/)
})

test('签名与发布作业之间的替换会中止发布', t => {
  const dir = mkdtempSync(join(tmpdir(), 'bork-release-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const key = generateKeyPairSync('ed25519').privateKey
  const pin = keyHex(key)
  for (const name of Object.keys(directDownloads)) writeFileSync(join(dir, name), name)
  const ipa = 'Bork-ios-unsigned.ipa'
  assert.throws(() => seal(dir, '2.0.0', key, pin), /Bork-ios-unsigned\.ipa/)
  writeFileSync(join(dir, ipa), ipa)
  assert.throws(() => seal(dir, '2.0.0', key, '0'.repeat(64)))
  seal(dir, '2.0.0', key, pin)
  checkBuild(dir, '2.0.0', pin)
  assert.throws(() => checkBuild(dir, '2.0.1', pin))
  for (const name of ['Bork.apk', ipa]) {
    writeFileSync(join(dir, name), 'modified')
    assert.throws(() => checkBuild(dir, '2.0.0', pin), /文件摘要不匹配/)
    writeFileSync(join(dir, name), name)
  }
})
