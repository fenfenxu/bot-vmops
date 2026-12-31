/* Shared by the console and the Style 3 review viewer.
   No imports: the console loads it as a module, the review page inlines it in <head>.
   Preference is stored at bot-vm-ops.theme and shared by both surfaces on the same origin. */
(function () {
  var STORAGE_KEY = 'bot-vm-ops.theme'
  var listeners = []

  function normalizePreference(value) {
    return value === 'light' || value === 'dark' || value === 'system' ? value : 'system'
  }

  function resolveTheme(preference, systemDark) {
    var pref = normalizePreference(preference)
    if (pref === 'light' || pref === 'dark') return pref
    return systemDark ? 'dark' : 'light'
  }

  function systemIsDark() {
    return typeof window !== 'undefined'
      && typeof window.matchMedia === 'function'
      && window.matchMedia('(prefers-color-scheme: dark)').matches
  }

  function readPreference() {
    try {
      if (typeof localStorage === 'undefined') return 'system'
      return normalizePreference(localStorage.getItem(STORAGE_KEY))
    } catch {
      return 'system'
    }
  }

  function setSwitchOpen(root, open) {
    if (!root) return
    if (open) root.setAttribute('data-open', 'true')
    else root.removeAttribute('data-open')
    var toggle = root.querySelector('[data-theme-toggle]')
    if (toggle) toggle.setAttribute('aria-expanded', open ? 'true' : 'false')
  }

  function closeSwitches() {
    if (typeof document === 'undefined') return
    var open = document.querySelectorAll('[data-theme-switch][data-open="true"]')
    for (var i = 0; i < open.length; i++) setSwitchOpen(open[i], false)
  }

  function paintControls(preference) {
    if (typeof document === 'undefined') return
    var switches = document.querySelectorAll('[data-theme-switch]')
    for (var i = 0; i < switches.length; i++) {
      var choices = switches[i].querySelectorAll('[data-theme-choice]')
      var label = ''
      for (var j = 0; j < choices.length; j++) {
        var on = choices[j].getAttribute('data-theme-choice') === preference
        choices[j].setAttribute('aria-pressed', on ? 'true' : 'false')
        choices[j].classList.toggle('active', on)
        if (on) label = choices[j].textContent || ''
      }
      var current = switches[i].querySelector('[data-theme-current]')
      if (current && label) current.textContent = label
    }
  }

  function apply(resolved, preference) {
    if (typeof document === 'undefined') return resolved
    var root = document.documentElement
    root.setAttribute('data-theme', resolved)
    root.setAttribute('data-theme-preference', preference)
    root.style.colorScheme = resolved
    var meta = document.querySelector('meta[name="theme-color"]')
    if (meta) meta.setAttribute('content', resolved === 'dark' ? '#101614' : '#f6f8f9')
    paintControls(preference)
    for (var i = 0; i < listeners.length; i++) {
      try { listeners[i]() } catch { /* a listener must not break theme application */ }
    }
    try {
      window.dispatchEvent(new CustomEvent('vmops-theme', { detail: { theme: resolved, preference: preference } }))
    } catch { /* document without a window event target */ }
    return resolved
  }

  function sync() {
    var preference = readPreference()
    return apply(resolveTheme(preference, systemIsDark()), preference)
  }

  function setPreference(value) {
    var preference = normalizePreference(value)
    try { localStorage.setItem(STORAGE_KEY, preference) } catch { /* private mode */ }
    apply(resolveTheme(preference, systemIsDark()), preference)
    return preference
  }

  function bindControls() {
    if (typeof document === 'undefined') return
    paintControls(readPreference())
    document.addEventListener('click', function (event) {
      var target = event.target
      if (!target || typeof target.closest !== 'function') return
      var choice = target.closest('[data-theme-choice]')
      if (choice) {
        setPreference(choice.getAttribute('data-theme-choice'))
        closeSwitches()
        return
      }
      var toggle = target.closest('[data-theme-toggle]')
      if (toggle) {
        var root = toggle.closest('[data-theme-switch]')
        var open = root && root.getAttribute('data-open') === 'true'
        closeSwitches()
        if (!open) setSwitchOpen(root, true)
        return
      }
      closeSwitches()
    })
    document.addEventListener('keydown', function (event) {
      if (event.key === 'Escape') closeSwitches()
    })
  }

  function watchSystem() {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return
    var media = window.matchMedia('(prefers-color-scheme: dark)')
    var onChange = function () {
      if (readPreference() === 'system') sync()
    }
    if (typeof media.addEventListener === 'function') media.addEventListener('change', onChange)
    else if (typeof media.addListener === 'function') media.addListener(onChange)
    window.addEventListener('storage', function (event) {
      if (event.key === STORAGE_KEY) sync()
    })
  }

  sync()
  watchSystem()
  if (typeof document !== 'undefined') {
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bindControls)
    else bindControls()
  }

  globalThis.VmopsTheme = {
    STORAGE_KEY: STORAGE_KEY,
    normalizePreference: normalizePreference,
    resolveTheme: resolveTheme,
    readPreference: readPreference,
    setPreference: setPreference,
    sync: sync,
    subscribe: function (listener) {
      listeners.push(listener)
      return function () {
        var index = listeners.indexOf(listener)
        if (index >= 0) listeners.splice(index, 1)
      }
    },
  }
})()
