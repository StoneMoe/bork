const platforms = {
  windows: { name: 'Windows', arch: 'x64', file: 'bork.exe' },
  mac: { name: 'macOS', arch: 'ARM64', file: 'Bork-macos-arm64.zip' },
  linux: { name: 'Linux', arch: 'x86_64', file: 'bork-linux-x86_64' },
  android: { name: 'Android', arch: 'ARM64 / x86_64', file: 'Bork.apk' },
  ios: { name: 'iOS', arch: 'iOS 16+', file: 'Bork-ios-unsigned.ipa' },
}

const $ = selector => document.querySelector(selector)
const release = window.borkRelease
const releases = 'https://github.com/StoneMoe/bork/releases'
const language = $('#language')
const dialog = $('dialog')
const device = detectDevice(navigator.userAgent)
const platform = platforms[device]

function detectDevice(ua) {
  // iPad 的桌面模式可能报告 Macintosh。Android 也包含 Linux。
  if (/iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) return 'ios'
  if (/Android/.test(ua)) return 'android'
  if (/Windows NT/.test(ua) && !/Win32; x86/.test(ua)) return 'windows'
  if (/Macintosh/.test(ua)) return 'mac'
  if (/Linux x86_64/.test(ua)) return 'linux'
}

function locale(tag) {
  if (/^zh/i.test(tag)) return /Hant|TW|HK|MO/i.test(tag) ? 'zh-TW' : 'zh-CN'
  return tag.split('-')[0]
}

function arch(item) {
  return item === platforms.mac ? messages[language.value].apple : item.arch
}

function fileInfo(item) {
  const asset = release?.assets[item.file]
  const text = messages[language.value]
  if (!asset) return arch(item) + ' · ' + (item === platforms.ios ? text.noIpa : text.empty)
  const size = (asset.size / 1048576).toLocaleString(language.value, {
    maximumFractionDigits: 1,
  })
  return [arch(item), size + ' MB', 'v' + release.version].join('  ·  ')
}

function renderMirrors(container, item) {
  const asset = release?.assets[item.file]
  container.replaceChildren()
  for (const { name, url } of asset?.mirrors ?? []) {
    const link = $('#mirror').content.firstElementChild.cloneNode(true)
    link.href = url
    link.querySelector('span').textContent = name
    link.setAttribute('aria-label', name + ' · ' + item.file)
    container.append(link)
  }
}

function showGuide(id) {
  const item = platforms[id]
  const text = messages[language.value]
  const ios = id === 'ios'
  $('#platformName').textContent = ios ? text.iosTitle : item.name
  $('dialog .os use').setAttribute('href', '#' + id)
  $('#details').textContent = fileInfo(item)
  $('#instructions').textContent = text[id + 'Guide']
  $('#iosMethods').hidden = !ios
  dialog.classList.toggle('ios', ios)
  if (ios) {
    for (const method of dialog.querySelectorAll('details')) method.open = false
    $('#iosMethods details').open = true
  }
  $('dialog code').hidden = id !== 'linux'
  const download = $('#download')
  const asset = release?.assets[item.file]
  download.hidden = !asset
  if (asset) download.href = asset.url
  else download.removeAttribute('href')
  $('#download span').textContent = ios ? text.downloadIpa : item.file
  renderMirrors($('#guideMirrors'), item)
  dialog.showModal()
  dialog.scrollTop = 0
}

function renderChoices() {
  const choices = $('#choices')
  choices.replaceChildren()
  for (const [id, item] of Object.entries(platforms)) {
    const button = $('#choice').content.firstElementChild.cloneNode(true)
    button.querySelector('.os use').setAttribute('href', '#' + id)
    button.querySelector('strong').textContent = item.name
    button.querySelector('small').textContent = id === 'ios' ? messages[language.value].iosCard : arch(item)
    button.onclick = () => showGuide(id)
    choices.append(button)
  }
  $('#platforms').hidden = false
}

function render() {
  const text = messages[language.value]
  document.documentElement.lang = language.value
  document.title = text.title
  language.setAttribute('aria-label', text.language)
  $('#close').setAttribute('aria-label', text.close)
  $('#currentLang').textContent = language.selectedOptions[0].text
  for (const node of document.querySelectorAll('[data-text]')) node.textContent = text[node.dataset.text]
  renderChoices()

  if (release) {
    $('#notes').href = releases + '/tag/v' + release.version
    $('#notes').hidden = false
  }
  if (device === 'ios') {
    $('#primary').hidden = true
    $('#iosGuide').hidden = false
    $('#iosGuide').onclick = () => showGuide('ios')
    $('#status').textContent = fileInfo(platform)
  } else if (platform && release?.assets[platform.file]) {
    $('#primary').href = release.assets[platform.file].url
    renderMirrors($('#primaryMirrors'), platform)
    $('#primary use').setAttribute('href', '#down')
    $('#primary span').textContent = text.download.replace('{platform}', platform.name)
    $('#primary small').hidden = false
    $('#status').textContent = fileInfo(platform)
    $('#guide').hidden = false
    $('#guide').setAttribute('aria-label', text.install)
    $('#guide').onclick = () => showGuide(device)
  } else {
    $('#primary span').textContent = text.view
    $('#status').textContent = release ? 'v' + release.version : text.empty
  }
  $('.actions').hidden = false
}

dialog.addEventListener('click', event => {
  if (event.target !== dialog) return
  const rect = dialog.getBoundingClientRect()
  if (event.clientX < rect.left || event.clientX > rect.right ||
      event.clientY < rect.top || event.clientY > rect.bottom) dialog.close()
})

const preferred = new URLSearchParams(location.search).get('lang')
language.value = Object.hasOwn(messages, preferred) ? preferred
  : navigator.languages.map(locale).find(code => Object.hasOwn(messages, code)) || 'en'
language.onchange = () => {
  render()
  const url = new URL(location.href)
  url.searchParams.set('lang', language.value)
  history.replaceState(null, '', url)
}
render()
