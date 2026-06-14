// main.js — conductor-owned glue. Tiny, dependency-free.
// 1) reveal-on-scroll for .reveal elements
// 2) active-section highlight in the nav
// Sections are static HTML (assembled by build.sh) so there is no
// fetch/CORS dance — this only wires up progressive enhancement.

(() => {
  "use strict";

  const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ── reveal on scroll ─────────────────────────────────────────
  const revealables = document.querySelectorAll(".reveal");
  if (reduce || !("IntersectionObserver" in window)) {
    revealables.forEach((el) => el.classList.add("is-in"));
  } else {
    const io = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (e.isIntersecting) {
            e.target.classList.add("is-in");
            io.unobserve(e.target);
          }
        }
      },
      { rootMargin: "0px 0px -10% 0px", threshold: 0.08 }
    );
    revealables.forEach((el) => io.observe(el));
  }

  // ── active nav link ──────────────────────────────────────────
  const navLinks = [...document.querySelectorAll('.nav__links a[href^="#"]')];
  const byId = new Map(
    navLinks.map((a) => [a.getAttribute("href").slice(1), a])
  );
  const sections = [...byId.keys()]
    .map((id) => document.getElementById(id))
    .filter(Boolean);

  if (sections.length && "IntersectionObserver" in window) {
    const spy = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (e.isIntersecting) {
            navLinks.forEach((a) => a.classList.remove("is-active"));
            byId.get(e.target.id)?.classList.add("is-active");
          }
        }
      },
      { rootMargin: "-45% 0px -50% 0px", threshold: 0 }
    );
    sections.forEach((s) => spy.observe(s));
  }
})();
