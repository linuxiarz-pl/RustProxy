// Optional, account-scoped subtle animation of the sidebar r/p logo
// (Settings → Appearance → Interface → Animate logo). Off by default.
// Effects are short (≤1.2 s), run at random intervals, pause while the tab is
// hidden and are skipped entirely when the system asks for reduced motion.
const LOGO_ANIMATION_EFFECTS = Object.freeze(["spin-slash", "flip", "wave", "glow", "sheen", "glitch", "wobble"]);
const LOGO_ANIMATION_DURATION_MS = 1400;
let logoAnimationTimer = null, logoAnimationReset = null, logoAnimationLast = "", logoAnimationHoverBound = false;
function logoAnimationMark() { return document.querySelector(".sidebar a.brand > .brand-mark") || document.querySelector("a.brand > .brand-mark"); }
function logoAnimationReducedMotion() { return window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches === true; }
function prepareLogoAnimationMark(mark) {
    if (mark.dataset.logoPrepared === "true") return;
    // Wrap the bare "r" and "p" text nodes so each letter can be transformed on its own.
    for (const node of [...mark.childNodes]) {
        if (node.nodeType !== Node.TEXT_NODE || !node.textContent.trim()) continue;
        const letter = document.createElement("b"); letter.className = "brand-letter"; letter.textContent = node.textContent.trim();
        node.replaceWith(letter);
    }
    mark.dataset.logoPrepared = "true";
}
function playLogoAnimation(effect) {
    const mark = logoAnimationMark();
    if (!mark || document.documentElement.dataset.logoAnimation !== "true" || document.hidden || logoAnimationReducedMotion() || mark.dataset.logoEffect) return;
    prepareLogoAnimationMark(mark);
    const choices = LOGO_ANIMATION_EFFECTS.filter(name => name !== logoAnimationLast);
    const next = LOGO_ANIMATION_EFFECTS.includes(effect) ? effect : choices[Math.floor(Math.random() * choices.length)];
    logoAnimationLast = next; mark.dataset.logoEffect = next;
    clearTimeout(logoAnimationReset);
    logoAnimationReset = setTimeout(() => { delete mark.dataset.logoEffect; }, LOGO_ANIMATION_DURATION_MS);
}
function scheduleLogoAnimation() {
    clearTimeout(logoAnimationTimer);
    if (document.documentElement.dataset.logoAnimation !== "true") return;
    const delay = 9000 + Math.random() * 14000;
    logoAnimationTimer = setTimeout(() => { playLogoAnimation(); scheduleLogoAnimation(); }, delay);
}
function setLogoAnimationEnabled(value) {
    const enabled = value === true;
    document.documentElement.dataset.logoAnimation = String(enabled);
    const input = $("ui-logo-animation"); if (input) input.checked = enabled;
    const mark = logoAnimationMark();
    if (!enabled) {
        clearTimeout(logoAnimationTimer); clearTimeout(logoAnimationReset); logoAnimationTimer = null;
        if (mark) delete mark.dataset.logoEffect;
        return false;
    }
    if (mark) prepareLogoAnimationMark(mark);
    if (!logoAnimationHoverBound) {
        mark?.closest("a.brand")?.addEventListener("mouseenter", () => playLogoAnimation());
        logoAnimationHoverBound = !!mark;
    }
    if (!logoAnimationTimer) { scheduleLogoAnimation(); setTimeout(() => playLogoAnimation(), 600); }
    return true;
}
document.addEventListener("visibilitychange", () => { if (!document.hidden && document.documentElement.dataset.logoAnimation === "true") scheduleLogoAnimation(); });
window.rustProxyLogoAnimation = { setEnabled: setLogoAnimationEnabled, play: playLogoAnimation, effects: LOGO_ANIMATION_EFFECTS };
