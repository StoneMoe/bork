// 仅在受信任的开发机执行一次。只通过 stdin 给 gh 传私钥，绝不将其作为命令行参数。
import { execFileSync } from 'node:child_process'
import { createHash, createPrivateKey, generateKeyPairSync, randomBytes } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs'
import { isAbsolute, join, relative, resolve, sep } from 'node:path'
import { keyHex, repo } from './release.mjs'

function requireThat(condition, message) {
  if (!condition) throw new Error(message)
}

function gh(args, input) {
  return execFileSync('gh', args, { input, encoding: 'utf8', env: { ...process.env, GH_HOST: 'github.com' } })
}

function api(path, method, data) {
  const args = ['api', 'repos/' + repo + path]
  if (method) args.push('-X', method)
  if (data) args.push('--input', '-')
  const result = gh(args, JSON.stringify(data))
  return result ? JSON.parse(result) : null
}

function list(path, field) {
  const pages = gh(['api', '--paginate', '--slurp', 'repos/' + repo + path + '?per_page=100'])
  return JSON.parse(pages).flatMap(page => page[field])
}

function keys(directory) {
  const pk = join(directory, 'update.pk8')
  const store = join(directory, 'android.p12')
  const pass = join(directory, 'android.pass')
  const tool = process.env.JAVA_HOME ? join(process.env.JAVA_HOME, 'bin', 'keytool') : 'keytool'
  if (![pk, pass, store].some(existsSync)) {
    const password = randomBytes(32).toString('hex')
    execFileSync(tool, ['-genkeypair', '-keystore', store, '-storetype', 'PKCS12',
      '-alias', 'bork', '-keyalg', 'RSA', '-keysize', '4096', '-validity', '36500',
      '-dname', 'CN=Bork', '-storepass:env', 'STORE_PASSWORD'],
      { env: { ...process.env, STORE_PASSWORD: password } })
    writeFileSync(pass, password, { mode: 0o600, flag: 'wx' })
    const { privateKey } = generateKeyPairSync('ed25519')
    writeFileSync(pk, privateKey.export({ type: 'pkcs8', format: 'der' }), { mode: 0o600, flag: 'wx' })
  }
  const secret = readFileSync(pk)
  const pin = keyHex(createPrivateKey({ key: secret, type: 'pkcs8', format: 'der' }))
  const password = readFileSync(pass, 'utf8').trim()
  const cert = execFileSync(tool, ['-exportcert', '-alias', 'bork', '-keystore', store,
    '-storepass:env', 'STORE_PASSWORD'], { env: { ...process.env, STORE_PASSWORD: password } })
  return { pin, secret: secret.toString('base64'), password, store: readFileSync(store).toString('base64'),
    fingerprint: createHash('sha256').update(cert).digest('hex') }
}

// main 未受保护时，其他写入者可以改动工作流。签名环境需由仓库所有者放行。
function environment(name, existing, reviewer) {
  const path = '/environments/' + name
  let created
  if (!existing.some(e => e.name.toLowerCase() === name)) {
    api(path, 'PUT', {
      deployment_branch_policy: { protected_branches: false, custom_branch_policies: true },
      reviewers: reviewer ? [{ type: 'User', id: reviewer }] : undefined,
    })
    created = api(path + '/deployment-branch-policies', 'POST', { name: 'main', type: 'branch' })
  }
  const env = api(path)
  if (reviewer) {
    const approval = env.protection_rules.find(r => r.type === 'required_reviewers')
    requireThat(approval?.reviewers.length === 1 && approval.reviewers[0].reviewer.id === reviewer,
      name + ' 需由仓库所有者审批，或先保护 main 分支')
  }
  requireThat(env.deployment_branch_policy?.custom_branch_policies, name + ' 必须启用指定分支策略')
  const rules = api(path + '/deployment-branch-policies')
  const rule = rules.branch_policies[0]
  // 部分 API 响应只含 ID 和名称。只有本次明确按 branch 创建的同一条规则可据此确认类型。
  const branch = rule?.type === 'branch' || (!rule?.type && created?.id && created.id === rule?.id)
  requireThat(rules.total_count === 1 && rule.name === 'main' && branch,
    name + ' 只能允许 main 分支部署')
}

function checkIdentity(variables, name, value, environment, secrets) {
  const previous = variables.find(v => v.name === name)
  if (previous) {
    requireThat(previous.value === value, '已有不同的 ' + name + '，请使用原始备份')
    return
  }
  // 公钥变量可能被单独删除。GitHub 不返回私钥内容，无法确定原身份时不覆盖。
  const stored = list('/environments/' + environment + '/secrets', 'secrets')
  requireThat(!stored.some(s => secrets.includes(s.name)),
    environment + ' 已有签名密钥，请先从原始备份核实并恢复 ' + name)
}

function setup(bundle) {
  const info = api('')
  const user = JSON.parse(gh(['api', 'user']))
  requireThat(info.id === 1322982813 && info.owner.id === user.id && info.default_branch === 'main',
    '请以 StoneMoe 登录，并确认仓库默认分支为 main')
  const pins = { BORK_UPDATE_KEY: bundle.pin, BORK_ANDROID_CERT: bundle.fingerprint }
  const variables = list('/actions/variables', 'variables')
  const existing = list('/environments', 'environments')
  // 仅禁止删分支也会标记为 protected。这里需要的是限制谁能更新 main。
  const restricted = api('/rules/branches/main').some(rule => rule.type === 'update')
  const reviewer = restricted ? null : user.id
  environment('bork-release', existing, reviewer)
  environment('bork-android', existing, reviewer)
  environment('bork-publish', existing)
  checkIdentity(variables, 'BORK_UPDATE_KEY', bundle.pin, 'bork-release', ['BORK_UPDATE_PRIVATE_KEY'])
  checkIdentity(variables, 'BORK_ANDROID_CERT', bundle.fingerprint, 'bork-android',
    ['BORK_ANDROID_KEYSTORE', 'BORK_ANDROID_PASSWORD'])
  // 未开启时 GitHub 的查询接口返回 404。先启用，已由上层强制开启时确认现状。
  try {
    api('/immutable-releases', 'PUT')
  } catch (error) {
    if (!api('/immutable-releases').enabled) throw error
  }
  for (const [name, value] of Object.entries(pins)) {
    if (!variables.some(v => v.name === name)) api('/actions/variables', 'POST', { name, value })
  }
  for (const [env, name, value] of [
    ['bork-release', 'BORK_UPDATE_PRIVATE_KEY', bundle.secret],
    ['bork-android', 'BORK_ANDROID_KEYSTORE', bundle.store],
    ['bork-android', 'BORK_ANDROID_PASSWORD', bundle.password],
  ]) {
    gh(['secret', 'set', name, '--repo', repo, '--env', env], value)
  }
  console.log('发布环境已配置，私钥已在本机目录保留。请离线备份并保护目录。')
}

const [mode, directory] = process.argv.slice(2)
requireThat(['prepare', 'configure'].includes(mode) && directory && isAbsolute(directory),
  '用法：node scripts/release/setup.mjs prepare|configure <仓库外的安全目录绝对路径>')
process.umask(0o077)
if (mode === 'prepare') mkdirSync(directory, { recursive: true, mode: 0o700 })
const root = realpathSync(resolve(import.meta.dirname, '../..'))
const path = realpathSync(directory)
const rel = relative(root, path)
requireThat(rel.startsWith('..' + sep) || rel === '..' || isAbsolute(rel),
  '密钥备份目录必须在项目外')
if (mode === 'configure') requireThat(existsSync(join(path, 'update.pk8')), '请先准备并备份密钥')
const bundle = keys(path)
console.log('Ed25519 公钥', bundle.pin)
console.log('APK 证书 SHA-256', bundle.fingerprint)
if (mode === 'configure') setup(bundle)
