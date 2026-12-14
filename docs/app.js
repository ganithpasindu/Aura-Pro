const GITHUB_OWNER = "ganithpasindu";
const GITHUB_REPO = "Aura-Pro";
const RELEASES_API = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/releases`;
const RELEASES_URL = `https://github.com/${GITHUB_OWNER}/${GITHUB_REPO}/releases`;
const LICENSE_API = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/license`;
const TARGET_EXE_NAME = "Aura_pro_Setup.exe";

const PHOTOS = [
  { src: "./images/dashboard.png", title: "Dashboard" },
  { src: "./images/led-setup.png", title: "LED Setup — 60 LEDs" },
  { src: "./images/settings.png", title: "Settings" }
];

const simState = {
  top: 20,
  bottom: 20,
  left: 10,
  right: 10,
  corner: "top-left",
  clockwise: true,
  offset: 0,
  pulseIndex: 0
};

document.addEventListener("DOMContentLoaded", () => {
  initMobileNav();
  initScrollBar();
  initReveal();
  initRadiatingAmbilight();
  loadGitHubReleases();
  loadGitHubLicense();
  initSimulator();
  initTuningLab();
  initHorizontalPhotos();
  initLightbox();
});

/* Mobile Navigation */
function initMobileNav() {
  const toggle = document.getElementById("nav-toggle");
  const links = document.getElementById("nav-links");
  if (!toggle || !links) return;

  toggle.addEventListener("click", () => {
    const isOpen = links.classList.toggle("open");
    toggle.setAttribute("aria-expanded", String(isOpen));
  });

  links.querySelectorAll("a").forEach((link) => {
    link.addEventListener("click", () => {
      links.classList.remove("open");
      toggle.setAttribute("aria-expanded", "false");
    });
  });
}

/* Scroll Progress */
function initScrollBar() {
  const bar = document.getElementById("scroll-progress");
  window.addEventListener(
    "scroll",
    () => {
      const max = document.documentElement.scrollHeight - window.innerHeight;
      const pct = max > 0 ? (window.scrollY / max) * 100 : 0;
      if (bar) bar.style.width = `${pct}%`;
    },
    { passive: true }
  );
}

/* Scroll Reveal */
function initReveal() {
  const observer = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          entry.target.classList.add("visible");
          observer.unobserve(entry.target);
        }
      });
    },
    { threshold: 0.1 }
  );
  document.querySelectorAll(".reveal").forEach((el) => observer.observe(el));
}

/* Wide Radiating Ambilight + Color-Shifting Center Rings */
function initRadiatingAmbilight() {
  const wideAura = document.getElementById("ambilight-wide-aura");
  const outerHalo = document.getElementById("ambilight-outer-halo");
  const colorField = document.getElementById("screen-color-field");
  const powerLed = document.getElementById("monitor-power-led");
  const ringOuter = document.getElementById("ring-outer");
  const ringMid = document.getElementById("ring-mid");
  const ringInner = document.getElementById("ring-inner");
  const coreGlow = document.getElementById("center-core-glow");

  if (!wideAura || !colorField) return;

  const themes = [
    {
      aura: "radial-gradient(ellipse at 15% 45%, rgba(59, 130, 246, 0.92), transparent 64%), radial-gradient(ellipse at 85% 45%, rgba(6, 182, 212, 0.92), transparent 64%), radial-gradient(ellipse at 50% 15%, rgba(99, 102, 241, 0.85), transparent 66%), radial-gradient(ellipse at 50% 90%, rgba(14, 165, 233, 0.85), transparent 66%)",
      halo: "radial-gradient(circle at 20% 50%, rgba(37, 99, 235, 0.75), transparent 68%), radial-gradient(circle at 80% 50%, rgba(6, 182, 212, 0.75), transparent 68%)",
      screen: "radial-gradient(circle at 30% 30%, #2563eb, transparent 55%), radial-gradient(circle at 70% 35%, #06b6d4, transparent 55%), radial-gradient(circle at 50% 72%, #6366f1, transparent 60%)",
      c1: "#ffffff",
      c2: "#38bdf8",
      c3: "#818cf8"
    },
    {
      aura: "radial-gradient(ellipse at 15% 45%, rgba(236, 72, 153, 0.9), transparent 64%), radial-gradient(ellipse at 85% 45%, rgba(139, 92, 246, 0.9), transparent 64%), radial-gradient(ellipse at 50% 15%, rgba(244, 114, 182, 0.85), transparent 66%), radial-gradient(ellipse at 50% 90%, rgba(59, 130, 246, 0.85), transparent 66%)",
      halo: "radial-gradient(circle at 20% 50%, rgba(236, 72, 153, 0.72), transparent 68%), radial-gradient(circle at 80% 50%, rgba(139, 92, 246, 0.72), transparent 68%)",
      screen: "radial-gradient(circle at 30% 30%, #ec4899, transparent 55%), radial-gradient(circle at 70% 35%, #8b5cf6, transparent 55%), radial-gradient(circle at 50% 72%, #3b82f6, transparent 60%)",
      c1: "#fdf2f8",
      c2: "#f472b6",
      c3: "#c084fc"
    },
    {
      aura: "radial-gradient(ellipse at 15% 45%, rgba(16, 185, 129, 0.9), transparent 64%), radial-gradient(ellipse at 85% 45%, rgba(14, 165, 233, 0.9), transparent 64%), radial-gradient(ellipse at 50% 15%, rgba(52, 211, 153, 0.85), transparent 66%), radial-gradient(ellipse at 50% 90%, rgba(37, 99, 235, 0.85), transparent 66%)",
      halo: "radial-gradient(circle at 20% 50%, rgba(16, 185, 129, 0.72), transparent 68%), radial-gradient(circle at 80% 50%, rgba(14, 165, 233, 0.72), transparent 68%)",
      screen: "radial-gradient(circle at 30% 30%, #10b981, transparent 55%), radial-gradient(circle at 70% 35%, #0ea5e9, transparent 55%), radial-gradient(circle at 50% 72%, #2563eb, transparent 60%)",
      c1: "#ecfdf5",
      c2: "#34d399",
      c3: "#38bdf8"
    },
    {
      aura: "radial-gradient(ellipse at 15% 45%, rgba(245, 158, 11, 0.92), transparent 64%), radial-gradient(ellipse at 85% 45%, rgba(239, 68, 68, 0.9), transparent 64%), radial-gradient(ellipse at 50% 15%, rgba(251, 191, 36, 0.85), transparent 66%), radial-gradient(ellipse at 50% 90%, rgba(139, 92, 246, 0.85), transparent 66%)",
      halo: "radial-gradient(circle at 20% 50%, rgba(245, 158, 11, 0.75), transparent 68%), radial-gradient(circle at 80% 50%, rgba(239, 68, 68, 0.75), transparent 68%)",
      screen: "radial-gradient(circle at 30% 30%, #f59e0b, transparent 55%), radial-gradient(circle at 70% 35%, #ef4444, transparent 55%), radial-gradient(circle at 50% 72%, #8b5cf6, transparent 60%)",
      c1: "#fffbeb",
      c2: "#fbbf24",
      c3: "#fb7185"
    }
  ];

  let idx = 0;
  const applyTheme = (t) => {
    wideAura.style.background = t.aura;
    if (outerHalo) outerHalo.style.background = t.halo;
    colorField.style.background = t.screen;
    if (ringOuter) {
      ringOuter.style.borderTopColor = t.c1;
      ringOuter.style.borderRightColor = t.c2;
    }
    if (ringMid) {
      ringMid.style.borderBottomColor = t.c2;
      ringMid.style.borderLeftColor = t.c3;
    }
    if (ringInner) {
      ringInner.style.borderTopColor = t.c1;
      ringInner.style.borderBottomColor = t.c3;
    }
    if (coreGlow) {
      coreGlow.style.background = t.c1;
      coreGlow.style.boxShadow = `0 0 22px ${t.c1}, 0 0 42px ${t.c2}`;
    }
    if (powerLed) {
      powerLed.style.background = t.c2;
      powerLed.style.boxShadow = `0 0 10px ${t.c2}`;
    }
  };

  applyTheme(themes[0]);
  setInterval(() => {
    idx = (idx + 1) % themes.length;
    applyTheme(themes[idx]);
  }, 3200);
}

/* Helpers */
function formatBytes(bytes) {
  if (!bytes && bytes !== 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let i = 0;
  let n = bytes;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(1)} ${units[i]}`;
}

function formatDate(iso) {
  if (!iso) return "";
  return new Date(iso).toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric"
  });
}

function markdownToHtml(md) {
  if (!md || !md.trim()) return "<p>No release notes available.</p>";
  const lines = md.replace(/\r\n/g, "\n").split("\n");
  let out = "";
  let inList = false;

  const fmt = (s) =>
    s
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>")
      .replace(/`([^`]+)`/g, "<code>$1</code>");

  for (const raw of lines) {
    const line = raw.trim();
    if (!line) {
      if (inList) { out += "</ul>"; inList = false; }
      continue;
    }
    if (line.startsWith("### ")) {
      if (inList) { out += "</ul>"; inList = false; }
      out += `<h4>${fmt(line.slice(4))}</h4>`;
    } else if (line.startsWith("## ") || line.startsWith("# ")) {
      if (inList) { out += "</ul>"; inList = false; }
      out += `<h3>${fmt(line.replace(/^#{1,2}\s+/, ""))}</h3>`;
    } else if (/^[-*+]\s+/.test(line)) {
      if (!inList) { out += "<ul>"; inList = true; }
      out += `<li>${fmt(line.replace(/^[-*+]\s+/, ""))}</li>`;
    } else {
      if (inList) { out += "</ul>"; inList = false; }
      out += `<p>${fmt(line)}</p>`;
    }
  }
  if (inList) out += "</ul>";
  return out;
}

/* Find any setup .exe regardless of version suffix (e.g. Aura_pro_Setup_2.1.0.exe or Aura_pro_Setup.exe) */
function findAuraSetupExe(release) {
  if (!release || !Array.isArray(release.assets)) return null;

  const exeAssets = release.assets.filter(
    (a) => typeof a.name === "string" && a.name.toLowerCase().endsWith(".exe")
  );
  if (!exeAssets.length) return null;

  return (
    exeAssets.find((a) => a.name.toLowerCase().includes("aura_pro_setup")) ||
    exeAssets.find((a) => a.name.toLowerCase().includes("setup")) ||
    exeAssets[0]
  );
}

/* Load GitHub Releases */
async function loadGitHubReleases() {
  try {
    const res = await fetch(RELEASES_API, {
      headers: { Accept: "application/vnd.github+json" }
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);

    const list = await res.json();
    const releases = Array.isArray(list) ? list.filter((r) => !r.draft) : [];

    if (!releases.length) {
      showReleaseFallback("No published releases found on GitHub.");
      return;
    }

    renderPrimaryRelease(releases[0]);
    populateReleaseDropdown(releases);
  } catch (err) {
    console.error("GitHub release fetch error:", err);
    showReleaseFallback("Unable to load GitHub releases right now.");
  }
}

function renderPrimaryRelease(rel) {
  const tag = rel.tag_name || "";
  const date = rel.published_at ? formatDate(rel.published_at) : "";
  const exe = findAuraSetupExe(rel);
  const displayName = exe ? exe.name : TARGET_EXE_NAME;

  document.getElementById("latest-release-title").textContent = displayName;
  document.getElementById("latest-release-meta").textContent = [
    tag,
    date ? `Published ${date}` : "",
    exe ? formatBytes(exe.size) : "Setup .exe not found in release"
  ]
    .filter(Boolean)
    .join(" • ");

  const mainBtn = document.getElementById("latest-exe-btn");
  if (exe) {
    mainBtn.href = exe.browser_download_url;
    mainBtn.textContent = `Download ${exe.name}`;
  } else {
    mainBtn.href = rel.html_url || RELEASES_URL;
    mainBtn.textContent = "Open Release ↗";
  }

  document.getElementById("changelog-tag").textContent = tag || "Notes";
  document.getElementById("changelog-body").innerHTML = markdownToHtml(rel.body);
}

function populateReleaseDropdown(releases) {
  const sel = document.getElementById("previous-release-select");
  const exeBtn = document.getElementById("selected-release-exe-btn");

  sel.innerHTML = releases
    .map((r, idx) => {
      const label = `${r.tag_name}${r.name && r.name !== r.tag_name ? ` — ${r.name}` : ""}`;
      return `<option value="${idx}">${label}</option>`;
    })
    .join("");

  const update = () => {
    const r = releases[Number(sel.value) || 0];
    if (!r) return;

    const exe = findAuraSetupExe(r);
    if (exe) {
      exeBtn.href = exe.browser_download_url;
      exeBtn.textContent = `Download ${exe.name} (${formatBytes(exe.size)})`;
    } else {
      exeBtn.href = r.html_url || RELEASES_URL;
      exeBtn.textContent = "Open Release ↗";
    }

    document.getElementById("changelog-tag").textContent = r.tag_name || "Notes";
    document.getElementById("changelog-body").innerHTML = markdownToHtml(r.body);
  };

  sel.addEventListener("change", update);
  update();
}

function showReleaseFallback(msg) {
  document.getElementById("latest-release-title").textContent = TARGET_EXE_NAME;
  document.getElementById("latest-release-meta").textContent = msg;
  document.getElementById("changelog-body").innerHTML = `<p>${msg}</p>`;
}

/* Load LICENSE Directly from GitHub Repository */
async function loadGitHubLicense() {
  const pre = document.getElementById("github-license-text");
  if (!pre) return;

  try {
    const res = await fetch(LICENSE_API, {
      headers: { Accept: "application/vnd.github+json" }
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);

    const data = await res.json();
    if (data && data.content) {
      const decoded = atob(data.content.replace(/\n/g, ""));
      pre.textContent = decoded;
    } else {
      pre.textContent = "License file not available via GitHub API.";
    }
  } catch (err) {
    console.error("Failed to fetch GitHub license:", err);
    pre.textContent = "Could not load license from GitHub.";
  }
}

/* Horizontal Animated Photo Carousel (Non-Marquee) */
function initHorizontalPhotos() {
  const track = document.getElementById("h-carousel-track");
  const viewport = document.getElementById("h-carousel-viewport");
  const dotsBox = document.getElementById("carousel-dots");
  const prevBtn = document.getElementById("slide-prev-btn");
  const nextBtn = document.getElementById("slide-next-btn");
  if (!track || !viewport) return;

  track.innerHTML = PHOTOS.map(
    (p, i) => `
    <article class="h-photo-slide" style="transition-delay: ${Math.min(i * 0.08, 0.35)}s;" data-src="${p.src}" data-title="${p.title}">
      <div class="h-photo-img-wrap">
        <img src="${p.src}" alt="${p.title}" loading="lazy" />
      </div>
      <div class="h-photo-caption">${p.title}</div>
    </article>
  `
  ).join("");

  const slides = Array.from(track.querySelectorAll(".h-photo-slide"));

  // Staggered horizontal slide-in animation when section enters view
  const slideObserver = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          slides.forEach((s) => s.classList.add("in-view"));
          slideObserver.unobserve(entry.target);
        }
      });
    },
    { threshold: 0.12 }
  );
  slideObserver.observe(viewport);

  // Dots & Prev/Next controls
  if (dotsBox) {
    dotsBox.innerHTML = PHOTOS.map(
      (_, idx) => `<button type="button" class="c-dot ${idx === 0 ? "active" : ""}" data-idx="${idx}" aria-label="Photo ${idx + 1}"></button>`
    ).join("");

    const dots = Array.from(dotsBox.querySelectorAll(".c-dot"));

    const scrollToSlide = (index) => {
      const clamped = Math.max(0, Math.min(slides.length - 1, index));
      const target = slides[clamped];
      if (!target) return;
      viewport.scrollTo({
        left: target.offsetLeft - viewport.offsetLeft,
        behavior: "smooth"
      });
      dots.forEach((d, i) => d.classList.toggle("active", i === clamped));
    };

    dots.forEach((dot) => {
      dot.addEventListener("click", () => scrollToSlide(Number(dot.dataset.idx)));
    });

    prevBtn?.addEventListener("click", () => {
      const step = Math.max(320, viewport.clientWidth * 0.75);
      viewport.scrollBy({ left: -step, behavior: "smooth" });
    });

    nextBtn?.addEventListener("click", () => {
      const step = Math.max(320, viewport.clientWidth * 0.75);
      viewport.scrollBy({ left: step, behavior: "smooth" });
    });

    viewport.addEventListener(
      "scroll",
      () => {
        const currentLeft = viewport.scrollLeft + viewport.offsetLeft;
        let closest = 0;
        let bestDist = Infinity;
        slides.forEach((s, i) => {
          const dist = Math.abs(s.offsetLeft - currentLeft);
          if (dist < bestDist) {
            bestDist = dist;
            closest = i;
          }
        });
        dots.forEach((d, i) => d.classList.toggle("active", i === closest));
      },
      { passive: true }
    );
  }
}

/* Interactive LED Simulator */
function initSimulator() {
  const topInp = document.getElementById("led-top");
  const botInp = document.getElementById("led-bottom");
  const leftInp = document.getElementById("led-left");
  const rightInp = document.getElementById("led-right");
  const dirBtn = document.getElementById("dir-toggle-btn");
  const minusBtn = document.getElementById("offset-minus-btn");
  const plusBtn = document.getElementById("offset-plus-btn");
  const resetBtn = document.getElementById("offset-reset-btn");

  const readCounts = () => {
    simState.top = Math.max(1, Math.min(80, Number(topInp.value) || 0));
    simState.bottom = Math.max(0, Math.min(80, Number(botInp.value) || 0));
    simState.left = Math.max(0, Math.min(60, Number(leftInp.value) || 0));
    simState.right = Math.max(0, Math.min(60, Number(rightInp.value) || 0));
    drawSimulator();
  };

  [topInp, botInp, leftInp, rightInp].forEach((inp) => inp.addEventListener("input", readCounts));

  document.querySelectorAll("#start-corner-group .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("#start-corner-group .seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      simState.corner = btn.dataset.corner;
      drawSimulator();
    });
  });

  dirBtn.addEventListener("click", () => {
    simState.clockwise = !simState.clockwise;
    dirBtn.textContent = simState.clockwise ? "↻ Clockwise" : "↺ Counter-CW";
    drawSimulator();
  });

  minusBtn.addEventListener("click", () => {
    simState.offset -= 1;
    drawSimulator();
  });

  plusBtn.addEventListener("click", () => {
    simState.offset += 1;
    drawSimulator();
  });

  resetBtn.addEventListener("click", () => {
    simState.offset = 0;
    drawSimulator();
  });

  setInterval(() => {
    const total = simState.top + simState.bottom + simState.left + simState.right;
    if (total > 0) {
      simState.pulseIndex = (simState.pulseIndex + 1) % total;
      highlightSimPulse(total);
    }
  }, 160);

  drawSimulator();
}

function drawSimulator() {
  const topRow = document.getElementById("sim-top-row");
  const botRow = document.getElementById("sim-bottom-row");
  const leftCol = document.getElementById("sim-left-col");
  const rightCol = document.getElementById("sim-right-col");

  const { top, bottom, left, right, corner, clockwise, offset } = simState;
  const total = top + bottom + left + right;

  const makeStrip = (el, count) => {
    el.innerHTML = "";
    const arr = [];
    for (let i = 0; i < count; i++) {
      const cell = document.createElement("span");
      cell.className = "led-dot-cell";
      el.appendChild(cell);
      arr.push(cell);
    }
    return arr;
  };

  const tCells = makeStrip(topRow, top);
  const rCells = makeStrip(rightCol, right);
  const bCells = makeStrip(botRow, bottom).reverse();
  const lCells = makeStrip(leftCol, left).reverse();

  const cwLoop = [...tCells, ...rCells, ...bCells, ...lCells];
  const ordered = clockwise ? cwLoop : [...cwLoop].reverse();

  let cornerShift = 0;
  if (corner === "top-right") cornerShift = top;
  else if (corner === "bottom-right") cornerShift = top + right;
  else if (corner === "bottom-left") cornerShift = top + right + bottom;

  const rotated = ordered.map((_, idx) => {
    const targetIdx = (((idx + cornerShift + offset) % total) + total) % total;
    return ordered[targetIdx];
  });

  simState.orderedCells = rotated;

  document.getElementById("sim-total-readout").textContent = `Total: ${total} LEDs`;
  document.getElementById("sim-big-count").textContent = `${total} LEDs`;
  document.getElementById("sim-offset-readout").textContent = `Offset: ${offset >= 0 ? `+${offset}` : offset}`;
  const cornerLabel = corner
    .split("-")
    .map((w) => w[0].toUpperCase() + w.slice(1))
    .join("-");
  document.getElementById("sim-start-info").textContent =
    `Start: ${cornerLabel} • ${clockwise ? "CW" : "CCW"}`;

  highlightSimPulse(total);
}

function highlightSimPulse(total) {
  const cells = simState.orderedCells || [];
  if (!cells.length) return;
  cells.forEach((c, idx) => {
    c.classList.remove("start-node", "active-node");
    if (idx === 0) c.classList.add("start-node");
    if (idx === simState.pulseIndex % total) c.classList.add("active-node");
  });
}

/* Tuning Lab — Dynamic Section Background Color */
function initTuningLab() {
  const ids = ["brightness", "gamma", "red", "green", "blue"];
  const sliders = Object.fromEntries(ids.map((id) => [id, document.getElementById(`sl-${id}`)]));
  const labels = Object.fromEntries(ids.map((id) => [id, document.getElementById(`val-${id}`)]));
  const section = document.getElementById("tuning-lab");
  const rgbText = document.getElementById("tuning-rgb-text");
  const resetBtn = document.getElementById("reset-tuning-btn");

  const updateBackground = () => {
    const b = parseFloat(sliders.brightness.value);
    const g = parseFloat(sliders.gamma.value);
    const r = parseFloat(sliders.red.value);
    const gr = parseFloat(sliders.green.value);
    const bl = parseFloat(sliders.blue.value);

    labels.brightness.textContent = b.toFixed(2);
    labels.gamma.textContent = g.toFixed(2);
    labels.red.textContent = r.toFixed(2);
    labels.green.textContent = gr.toFixed(2);
    labels.blue.textContent = bl.toFixed(2);

    const calc = (mult) => {
      const normalized = Math.min(1, Math.max(0, mult * b));
      const corrected = Math.pow(normalized, 1 / g);
      return Math.round(corrected * 255);
    };

    const cr = calc(r);
    const cg = calc(gr);
    const cb = calc(bl);

    if (section) {
      section.style.backgroundColor = `rgba(${cr}, ${cg}, ${cb}, 0.52)`;
    }
    rgbText.textContent = `RGB(${cr}, ${cg}, ${cb})`;
  };

  ids.forEach((id) => sliders[id].addEventListener("input", updateBackground));

  resetBtn.addEventListener("click", () => {
    sliders.brightness.value = "1.00";
    sliders.gamma.value = "2.20";
    sliders.red.value = "0.55";
    sliders.green.value = "0.78";
    sliders.blue.value = "1.00";
    updateBackground();
  });

  updateBackground();
}

/* Lightbox */
function initLightbox() {
  const lb = document.getElementById("lightbox");
  const img = document.getElementById("lightbox-img");
  const cap = document.getElementById("lightbox-caption");
  const close = document.getElementById("lightbox-close");

  document.getElementById("h-carousel-track")?.addEventListener("click", (e) => {
    const card = e.target.closest(".h-photo-slide");
    if (!card) return;
    img.src = card.dataset.src;
    img.alt = card.dataset.title;
    cap.textContent = card.dataset.title;
    lb.classList.add("open");
    lb.setAttribute("aria-hidden", "false");
  });

  const hide = () => {
    lb.classList.remove("open");
    lb.setAttribute("aria-hidden", "true");
  };

  close?.addEventListener("click", hide);
  lb?.addEventListener("click", (e) => {
    if (e.target === lb) hide();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") hide();
  });
}
