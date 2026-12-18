import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, repo } from '../scripts/release/release.mjs'
import sources from '../scripts/release/mirrors.json' with { type: 'json' }

// 两个 CLI 各自只接收需要的凭据。本地预览还要让 gh 找到用户的登录配置。
export function ghRelease(...args) {
  const { PATH, HOME, APPDATA, XDG_CONFIG_HOME, GH_CONFIG_DIR, GH_TOKEN, GITHUB_TOKEN } = process.env
  return execFileSync('gh', ['release', ...args, '--repo', repo], {
    env: { PATH, HOME, APPDATA, XDG_CONFIG_HOME, GH_CONFIG_DIR, GH_TOKEN: GH_TOKEN || GITHUB_TOKEN },
    encoding: 'utf8',
    timeout: 120_000,
  })
}

function put(path, key, ...headers) {
  const { PATH, R2_ACCOUNT_ID, R2_BUCKET, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY } = process.env
  // 公开的 Actions 日志不输出含存储桶和账户信息的命令及错误原文。
  execFileSync('aws', ['s3api', 'put-object', '--region', 'auto',
    '--endpoint-url', 'https://' + R2_ACCOUNT_ID + '.r2.cloudflarestorage.com',
    '--bucket', R2_BUCKET, '--key', key, '--body', path, ...headers],
  { env: { PATH, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY }, timeout: 45_000, stdio: 'pipe' })
}

function uploadPackages(dir, tag, files, signed) {
  const patterns = files.flatMap(file => ['--pattern', file])
  ghRelease('download', tag, '--dir', dir, ...patterns)
  for (const file of files) {
    const path = join(dir, file)
    const { size, sha256 } = describe(path)
    if (size !== signed[file].size || sha256 !== signed[file].sha256) {
      throw new Error('下载的附件与签名清单不匹配 ' + file)
    }
    put(path, tag + '/' + file, '--content-type', 'application/octet-stream',
      '--content-disposition', 'attachment', '--cache-control', 'public, max-age=31536000, immutable')
  }
}

async function checkSource(source, tag, files, signed) {
  // 检查用户实际访问的域名，避免将回源错误页当作安装包发布。
  const signal = AbortSignal.timeout(120_000)
  const base = source.origin + '/' + tag + '/'
  try {
    for (const file of files) {
      const response = await fetch(base + file, { signal, redirect: 'error' })
      if (response.status !== 200) throw new Error(file + ' HTTP ' + response.status)
      const hash = createHash('sha256')
      for await (const chunk of response.body) hash.update(chunk)
      if (hash.digest('hex') !== signed[file].sha256) throw new Error(file + ' 摘要不匹配')
    }
    return { name: source.name, base }
  } catch (error) {
    console.warn('::warning::隐藏 ' + source.name + ' 下载链接：' + error.message)
  }
}

function publishMirror(dir, tag, files, signed, manifest) {
  const required = ['R2_ACCOUNT_ID', 'R2_BUCKET', 'AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY']
  if (!required.every(key => process.env[key])) {
    console.warn('::warning::R2 配置不完整，跳过上传')
    return
  }
  try {
    uploadPackages(dir, tag, files, signed)
  } catch {
    console.warn('::warning::安装包同步失败，跳过更新清单上传')
    return
  }
  // 先发布全部安装包，最后再更新可变清单。清单写入失败不影响固定版本的下载链接。
  try {
    const path = join(dir, 'bork-update.json')
    writeFileSync(path, manifest)
    put(path, 'bork-update.json', '--content-type', 'application/json', '--cache-control', 'public, max-age=300')
  } catch {
    console.warn('::warning::备用更新清单同步失败')
  }
}

export async function syncMirrors(dir, tag, assets, signed, manifest) {
  const files = Object.keys(assets)
  publishMirror(dir, tag, files, signed, manifest)
  // 重跑部署时，公开地址可能已提供这一版安装包。
  const checked = await Promise.all(sources.map(source => checkSource(source, tag, files, signed)))
  for (const { name, base } of checked.filter(Boolean)) {
    for (const file of files) assets[file].mirrors.push({ name, url: base + file })
  }
}
