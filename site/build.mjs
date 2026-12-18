import { cpSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { checkManifest, directDownloads, iosPackage, repo } from '../scripts/release/release.mjs'
import { ghRelease, syncMirrors } from './mirrors.mjs'

const root = resolve(import.meta.dirname, '..')
const build = join(root, 'build')
const output = join(build, 'site')
const releases = 'https://github.com/' + repo + '/releases'

function latestTag() {
  // 只有查询成功且没有正式版时才显示未发布。接口错误或刚发布的版本尚不可见时保留线上站点。
  const releases = JSON.parse(ghRelease('list', '--limit', '1', '--exclude-drafts', '--exclude-pre-releases',
    '--json', 'tagName,isLatest,isImmutable'))
  const expected = process.env.BORK_VERSION
  if (!expected && releases.length === 0) return null
  const [release] = releases
  if (!release?.isLatest || !release.isImmutable || !/^v\d+\.\d+\.\d+$/.test(release.tagName)) {
    throw new Error('最新正式版必须是不可变发行，且标签与版本号一致')
  }
  if (expected && release.tagName !== 'v' + expected) throw new Error('最新正式版与本次发布不一致')
  return release.tagName
}

async function latestRelease() {
  const tag = latestTag()
  if (!tag) return null
  const version = tag.slice(1)
  const manifest = ghRelease('download', tag, '--pattern', 'bork-update.json', '--output', '-')
  const envelope = JSON.parse(manifest)
  const signed = checkManifest(envelope, version, process.env.BORK_UPDATE_KEY)
  const published = JSON.parse(ghRelease('view', tag, '--json', 'assets')).assets
  const assets = {}
  for (const name of [...Object.keys(directDownloads), iosPackage]) {
    const asset = published.find(item => item.name === name)
    // 早期正式版尚未发布 IPA。清单和附件只缺一方时仍须阻止部署。
    if (name === iosPackage && !asset && !Object.hasOwn(signed, name)) continue
    if (!asset || asset.size !== signed[name]?.size || asset.digest !== 'sha256:' + signed[name].sha256) {
      throw new Error('GitHub 附件与签名清单不匹配 ' + name)
    }
    assets[name] = { size: asset.size, url: releases + '/latest/download/' + name, mirrors: [] }
  }
  if (mode === '--sync') await syncMirrors(temp, tag, assets, signed, manifest)
  return { version, assets }
}

// Pages 归档会展开符号链接，拒绝将链接指向的仓库文件一起公开。
function rejectLinks(path) {
  if (lstatSync(path).isSymbolicLink()) throw new Error('主页不能包含符号链接')
  return true
}

function downloadLinks(asset, file, label = file) {
  const icon = '<svg aria-hidden="true"><use href="#down"/></svg>'
  const mirrors = asset.mirrors.map(({ name, url }) =>
    `<a href="${url}" aria-label="${name} · ${file}">${icon}${name}</a>`)
  return `<div class="downloads">
    <a class="primary" href="${asset.url}">${icon}<span>${label}</span><small>GitHub</small></a>
    <div class="mirrors">${mirrors.join('')}</div>
  </div>`
}

function copyPublic(site, release) {
  cpSync(join(import.meta.dirname, 'public'), site, { recursive: true, filter: rejectLinks })
  const index = join(site, 'index.html')
  const links = Object.entries(release?.assets ?? {})
    .filter(([name]) => name !== iosPackage)
    .map(([name, asset]) => downloadLinks(asset, name))
  const ipa = release?.assets[iosPackage]
  writeFileSync(index, readFileSync(index, 'utf8')
    .replace('<!-- download-links -->', links.join(' '))
    .replace('<!-- ipa -->', ipa ? downloadLinks(ipa, iosPackage, 'Download unsigned IPA') : 'No IPA is available yet.'))
  const brand = join(root, 'assets/brand')
  cpSync(join(brand, 'appicon.ico'), join(site, 'appicon.ico'), { filter: rejectLinks })
}

const [mode] = process.argv.slice(2)
if (mode && !['--latest', '--sync'].includes(mode)) throw new Error('用法：node site/build.mjs [--latest|--sync]')
mkdirSync(build, { recursive: true })
const temp = mkdtempSync(join(build, 'homepage-'))
try {
  const site = join(temp, 'site')
  const release = mode ? await latestRelease() : null
  copyPublic(site, release)
  writeFileSync(join(site, 'release.js'), 'window.borkRelease = ' + JSON.stringify(release) + ';\n')
  rmSync(output, { recursive: true, force: true })
  renameSync(site, output)
  console.log('主页已生成', release?.version ?? '尚未发布')
} finally {
  rmSync(temp, { recursive: true, force: true })
}
