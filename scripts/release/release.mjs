// 只依赖 Node 标准库和 GitHub CLI。签名作业不加载仓库的构建依赖，不执行下载的文件。
import { createHash, createPrivateKey, createPublicKey, sign, verify } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { appendFileSync, copyFileSync, lstatSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

export const repo = 'StoneMoe/bork'
const format = 'moe.iii.bork/update/v1'
const manifest = 'bork-update.json'
export const directDownloads = {
  'bork.exe': 'native-windows',
  'bork-linux-x86_64': 'native-linux',
  'Bork-macos-arm64.zip': 'native-mac',
  'Bork.apk': 'signed-android',
}
export const iosPackage = 'Bork-ios-unsigned.ipa'
const files = { ...directDownloads, [iosPackage]: 'native-ios' }
const versionPattern = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/
const buildEpoch = Date.UTC(2020, 0, 1)

function requireThat(condition, message) {
  if (!condition) throw new Error(message)
}

export function calendarVersion(tags, timestamp) {
  // 发布日按 UTC+8 计算，避免不同运行器的本地时区影响版本号。
  const date = new Date(timestamp + 8 * 60 * 60 * 1000)
  const year = date.getUTCFullYear()
  const day = (date.getUTCMonth() + 1) * 100 + date.getUTCDate()
  const versions = tags.filter(t => t.startsWith('v') && versionPattern.test(t.slice(1)))
    .map(t => t.slice(1).split('.').map(Number))
  const [lastYear, lastDay, lastSerial] = versions
    .sort((a, b) => b[0] - a[0] || b[1] - a[1] || b[2] - a[2])[0] ?? [0, 0, 0]
  requireThat(lastYear < year || (lastYear === year && lastDay <= day), '已有更晚的正式版本，请检查标签和构建日期')
  const serial = lastYear === year && lastDay === day ? lastSerial + 1 : 1
  requireThat(serial <= 65535, '当日序号超出 Windows 文件版本范围')
  return `${year}.${day}.${serial}`
}

function gh(...args) {
  return execFileSync('gh', args, { encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 })
}

function api(endpoint, method, body) {
  const args = method ? ['-X', method, '--input', '-'] : []
  const result = execFileSync('gh', ['api', 'repos/' + repo + '/' + endpoint, ...args],
    { input: JSON.stringify(body), encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 })
  return JSON.parse(result)
}

function nextVersion(build) {
  requireThat(api('git/ref/heads/main').object.sha === process.env.GITHUB_SHA, 'main 有新提交，请从最新提交发布')
  const tags = api('git/matching-refs/tags/v').map(item => item.ref.slice('refs/tags/'.length))
  // 发布前沿用规划作业的构建号，跨午夜后仍能复核同一个发布日。
  return calendarVersion(tags, buildEpoch + build * 1000)
}

function plan() {
  const key = process.env.BORK_UPDATE_KEY
  requireThat([key, process.env.BORK_ANDROID_CERT].every(value => /^[a-f0-9]{64}$/.test(value)),
    '请先按 scripts/release/README.md 配置更新公钥和 Android 证书')
  const build = Math.floor((Date.now() - buildEpoch) / 1000)
  const version = nextVersion(build)
  appendFileSync(process.env.GITHUB_OUTPUT, 'version=' + version + '\nbuild=' + build + '\n')
  console.log('Bork v' + version)
}

export function keyHex(key) {
  const jwk = createPublicKey(key).export({ format: 'jwk' })
  requireThat(jwk.crv === 'Ed25519', '必须使用 Ed25519 发布密钥')
  return Buffer.from(jwk.x, 'base64url').toString('hex')
}

export function describe(path) {
  const info = lstatSync(path)
  requireThat(info.isFile() && info.size > 0 && info.size <= 256 * 1024 * 1024, '发行物类型或大小错误')
  return { size: info.size, sha256: createHash('sha256').update(readFileSync(path)).digest('hex') }
}

function payload(dir, version) {
  requireThat(versionPattern.test(version), '无效的正式版本')
  const assets = {}
  for (const name of Object.keys(files)) assets[name] = describe(resolve(dir, name))
  return JSON.stringify({ format, version, assets })
}

export function seal(dir, version, key, pin) {
  requireThat(keyHex(key) === pin, '发布私钥与应用中固定的公钥不匹配')
  const data = payload(dir, version)
  const signature = sign(null, Buffer.from(data), key).toString('hex')
  writeFileSync(resolve(dir, manifest), JSON.stringify({ payload: data, signature }) + '\n', { flag: 'wx' })
}

function signBuild() {
  const key = createPrivateKey({ key: Buffer.from(process.env.BORK_UPDATE_PRIVATE_KEY, 'base64'),
    format: 'der', type: 'pkcs8' })
  mkdirSync('dist')
  for (const [name, source] of Object.entries(files)) {
    const path = resolve('incoming', source, name)
    requireThat(lstatSync(path).isFile(), '签名输入必须是常规文件')
    copyFileSync(path, resolve('dist', name))
  }
  seal('dist', process.env.BORK_VERSION, key, process.env.BORK_UPDATE_KEY)
}

export function checkManifest(envelope, version, pin) {
  const key = createPublicKey({ format: 'jwk', key: { kty: 'OKP', crv: 'Ed25519',
    x: Buffer.from(pin, 'hex').toString('base64url') } })
  requireThat(/^[0-9a-f]{128}$/.test(envelope.signature), '签名格式错误')
  requireThat(verify(null, Buffer.from(envelope.payload), key, Buffer.from(envelope.signature, 'hex')),
    '更新清单签名不匹配')
  const data = JSON.parse(envelope.payload)
  requireThat(data.format === format && data.version === version, '更新清单格式或版本不匹配')
  return data.assets
}

export function checkBuild(dir, version, pin) {
  const envelope = JSON.parse(readFileSync(resolve(dir, manifest), 'utf8'))
  checkManifest(envelope, version, pin)
  requireThat(envelope.payload === payload(dir, version), '文件摘要不匹配')
}

function publish() {
  const version = process.env.BORK_VERSION
  checkBuild('dist', version, process.env.BORK_UPDATE_KEY)
  requireThat(nextVersion(Number(process.env.BUNDLE_VERSION)) === version, '版本已变化，请重新发起发布')
  const tag = 'v' + version
  const names = [...Object.keys(files), manifest]
  const drafts = gh('api', 'repos/' + repo + '/releases', '--paginate', '--jq',
    '.[] | select(.draft == true) | .tag_name').split(/\r?\n/)
  requireThat(!drafts.includes(tag), '存在同名草稿。请先检查并清理上次未完成的发布')
  const draft = api('releases', 'POST', {
    tag_name: tag, name: 'Bork ' + tag, target_commitish: process.env.GITHUB_SHA,
    body: '**iOS** · IPA 供侧载使用，安装前请自行签名。\n\nThe iOS IPA is unsigned. Sign it before sideloading.\n\n',
    draft: true, generate_release_notes: true,
  })
  const endpoint = 'releases/' + draft.id
  gh('release', 'upload', tag, ...names.map(name => 'dist/' + name), '--repo', repo)
  const uploaded = api(endpoint)
  requireThat(uploaded.draft && uploaded.target_commitish === process.env.GITHUB_SHA &&
    uploaded.tag_name === tag && uploaded.assets.length === names.length, '草稿已变化')
  for (const name of names) {
    const asset = uploaded.assets.find(item => item.name === name)
    requireThat(asset?.digest === 'sha256:' + describe('dist/' + name).sha256, '草稿文件不匹配 ' + name)
  }
  const result = api(endpoint, 'PATCH', { draft: false, make_latest: 'true' })
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, '[Bork ' + tag + '](' + result.html_url + ')\n')
  requireThat(result.immutable, '已发布，但未启用不可变发行。请检查仓库设置')
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const actions = { plan, sign: signBuild, publish }
  const action = process.argv[2]
  requireThat(Object.hasOwn(actions, action), '请指定 plan、sign 或 publish')
  actions[action]()
}
