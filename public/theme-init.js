// Synchronous pre-paint theme bootstrap loaded via external script so strict
// production CSP (`script-src 'self'`) prevents Dark-Mode startup flash without
// requiring `'unsafe-inline'`.
(function () {
  try {
    var raw = window.localStorage.getItem("tetherdesk.settings.v2");
    if (!raw) return;
    var parsed = JSON.parse(raw);
    if (parsed && (parsed.theme === "dark" || parsed.theme === "light")) {
      document.documentElement.setAttribute("data-theme", parsed.theme);
    }
  } catch (_) {
    // Ignore storage parse errors before React hydrates.
  }
})();
