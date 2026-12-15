import { execFileSync } from 'node:child_process'
import {
  copyFileSync, cpSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync,
} from 'node:fs'
import { join, resolve } from 'node:path'
import { checkBuild, files, repo } from '../scripts/release/release.mjs'

const root = resolve(import.meta.dirname, '..')
const build = join(root, 'build')
const output = join(build, 'site')
const packages = Object.keys(files)

function gh(...args) {
  return execFileSync('gh', ['release', ...args, '--repo', repo], { encoding: 'utf8' })
}

function latestTag() {
  // 只有查询成功且没有正式版时才显示未发布。接口错误或刚发布的版本尚不可见时保留线上站点。
  const releases = JSON.parse(gh('list', '--limit', '1', '--exclude-drafts', '--exclude-pre-releases',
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

function download(dir, site) {
  const tag = latestTag()
  if (!tag) return null
  const version = tag.slice(1)
  const manifest = 'bork-update.json'
  const patterns = [...packages, manifest].flatMap(name => ['--pattern', name])
  gh('download', tag, '--dir', dir, ...patterns)
  checkBuild(dir, version, process.env.BORK_UPDATE_KEY)
  const { payload } = JSON.parse(readFileSync(join(dir, manifest), 'utf8'))
  const target = join(site, tag)
  mkdirSync(target)
  for (const name of packages) copyFileSync(join(dir, name), join(target, name))
  return { version, assets: JSON.parse(payload).assets }
}

// Pages 归档会展开符号链接，拒绝将链接指向的仓库文件一起公开。
function rejectLinks(path) {
  if (lstatSync(path).isSymbolicLink()) throw new Error('下载页不能包含符号链接')
  return true
}

function copyPublic(site) {
  cpSync(join(import.meta.dirname, 'public'), site, { recursive: true, filter: rejectLinks })
  if (!lstatSync(join(site, 'index.html')).isFile()) throw new Error('下载页缺少 index.html')
  const brand = join(root, 'assets/brand')
  cpSync(join(brand, 'appicon.ico'), join(site, 'appicon.ico'), { filter: rejectLinks })
}

const [mode] = process.argv.slice(2)
if (mode && mode !== '--latest') throw new Error('用法：node site/build.mjs [--latest]')
mkdirSync(build, { recursive: true })
const temp = mkdtempSync(join(build, 'downloads-'))
try {
  const site = join(temp, 'site')
  copyPublic(site)
  const release = mode ? download(temp, site) : null
  writeFileSync(join(site, 'release.js'), 'window.borkRelease = ' + JSON.stringify(release) + ';\n')
  rmSync(output, { recursive: true, force: true })
  renameSync(site, output)
  console.log('下载页已生成', release?.version ?? '尚未发布')
} finally {
  rmSync(temp, { recursive: true, force: true })
}
