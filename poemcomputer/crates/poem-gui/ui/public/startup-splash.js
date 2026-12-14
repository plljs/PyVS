// PoemAI 启动页：在界面和会话列表加载期间播放品牌动画，加载完成后淡出。
// 动画本体来自设计预览（poemai 启动动画），此处只去掉了预览栏，并接入应用就绪事件。
//
// 速度系数：SPEED 越大动画越快。基准时长 4500ms，所以时长 = 4500 / SPEED。
// 动画时长不能短于 MIN_DURATION_MS（1.5 秒），因此系数上限是 4500 / 1500 = 3。
(() => {
  "use strict";

  const BASE_DURATION_MS = 4500;
  const MIN_DURATION_MS = 1500;
  const DEFAULT_SPEED = 2; // 2.25 秒；可用 localStorage["poemai.splashSpeed"] 覆盖
  const MIN_SPEED = 0.25;
  const MAX_SPEED = BASE_DURATION_MS / MIN_DURATION_MS;
  const FAILSAFE_MS = 20000; // 应用迟迟不就绪时也不能一直挡住界面
  const FADE_MS = 280;

  const root = document.getElementById("poem-splash");
  if (!root) return;
  const CONFIG = { particlesPerRibbon: 84, particleSize: 1.6 };

  function readSpeed() {
    let value = DEFAULT_SPEED;
    try {
      const stored = Number(localStorage.getItem("poemai.splashSpeed"));
      if (Number.isFinite(stored) && stored > 0) value = stored;
    } catch { /* 存储不可用时使用默认值 */ }
    return Math.min(MAX_SPEED, Math.max(MIN_SPEED, value));
  }

  const TAU = Math.PI * 2;
  const SCORE_END = 3000;
  const $ = selector => root.querySelector(selector);
  const stage = root;
  const symbol = $("#splash-symbol");
  const motion = $("#splash-symbol-motion");
  const title = $("#splash-wordmark");
  const canvas = $("#splash-effects");
  const ctx = canvas.getContext("2d");
  const systemDark = matchMedia("(prefers-color-scheme: dark)");
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

  const clamp = n => Math.max(0, Math.min(1, n));
  const mix = (a, b, t) => a + (b - a) * t;
  const range = (t, a, b) => clamp((t - a) / (b - a));

  function smooth(n) {
    n = clamp(n);
    return n * n * (3 - 2 * n);
  }

  function lerpPoint(a, b, t) {
    return [mix(a[0], b[0], t), mix(a[1], b[1], t)];
  }

  function fmt(p) {
    return `${p[0].toFixed(2)} ${p[1].toFixed(2)}`;
  }

  // 每行分别存储折带两侧的三次贝塞尔控制点。
  const upperGeometry = [
    [[2,0],[15,0],[42,0],[62,0], [2,0],[3,29],[23,50],[53,50]],
    [[62,0],[85,0],[129,0],[153,0], [53,50],[78,50],[125,50],[148,50]],
    [[153,0],[179,0],[207,15],[217,33], [148,50],[170,50],[185,65],[188,80]],
    [[217,33],[220,72],[195,123],[135,123], [188,80],[178,88],[165,89],[151,89]],
    [[135,123],[122,123],[104,123],[91,123], [151,89],[126,89],[99,89],[75,89]],
    [[91,123],[49,123],[19,141],[1,171], [75,89],[34,89],[-2,120],[1,171]]
  ];

  const lowerGeometry = [
    [[2,256],[1,245],[1,233],[1,222], [2,256],[37,251],[61,230],[64,208]],
    [[1,222],[0,183],[16,157],[51,147], [64,208],[66,191],[77,181],[94,181]],
    [[51,147],[70,142],[92,142],[113,142], [94,181],[114,181],[134,181],[153,181]],
    [[113,142],[155,142],[185,128],[204,103], [153,181],[200,181],[235,143],[239,94]],
    [[204,103],[217,84],[224,62],[226,43], [239,94],[240,77],[236,59],[226,43]]
  ];

  function cut(curve, t) {
    const [a, b, c, d] = curve;
    const ab = lerpPoint(a, b, t);
    const bc = lerpPoint(b, c, t);
    const cd = lerpPoint(c, d, t);
    const abc = lerpPoint(ab, bc, t);
    const bcd = lerpPoint(bc, cd, t);
    return [a, ab, abc, lerpPoint(abc, bcd, t)];
  }

  function cubic(curve, reverse = false) {
    const points = reverse
      ? [curve[2], curve[1], curve[0]]
      : [curve[1], curve[2], curve[3]];
    return `C ${points.map(fmt).join(" ")}`;
  }

  function makeRibbon(name, rows, start, end) {
    let length = 0;

    const sections = rows.map(row => {
      const a = row.slice(0, 4);
      const b = row.slice(4);
      const from = length;
      const distances = [0];
      let prev = lerpPoint(a[0], b[0], .5);

      for (let i = 1; i <= 24; i++) {
        const p = lerpPoint(cut(a, i / 24)[3], cut(b, i / 24)[3], .5);
        length += Math.hypot(p[0] - prev[0], p[1] - prev[1]);
        distances.push(length - from);
        prev = p;
      }

      return {
        a, b, from, to: length, distances,
        forward: cubic(a),
        backward: cubic(b, true)
      };
    });

    return {
      sections, length, start, end,
      shape: $(`#splash-${name}-shape`),
      edge: $(`#splash-${name}-edge`),
      origin: sections[0].a[0],
      tip: sections[0].a[0],
      progress: -1
    };
  }

  const ribbons = [
    makeRibbon("upper", upperGeometry, 160, 1740),
    makeRibbon("lower", lowerGeometry, 690, 2180)
  ];

  function sectionParameter(section, distance) {
    const target = distance - section.from;
    const table = section.distances;

    for (let i = 1; i < table.length; i++) {
      if (target <= table[i]) {
        const span = table[i] - table[i - 1];
        const fraction = span ? (target - table[i - 1]) / span : 0;
        return (i - 1 + fraction) / (table.length - 1);
      }
    }
    return 1;
  }

  function grow(ribbon, time) {
    const u = range(time, ribbon.start, ribbon.end);
    const progress = .82 * smooth(u) + .18 * u;
    if (progress === ribbon.progress) return;
    ribbon.progress = progress;

    if (progress === 0) {
      ribbon.shape.removeAttribute("d");
      ribbon.edge.removeAttribute("d");
      ribbon.tip = ribbon.origin;
      return;
    }

    const distance = progress * ribbon.length;
    const forward = [];
    const backward = [];
    let a, b;

    for (const part of ribbon.sections) {
      if (distance <= part.from) break;

      if (distance >= part.to) {
        forward.push(part.forward);
        backward.push(part.backward);
        a = part.a[3];
        b = part.b[3];
      } else {
        const t = sectionParameter(part, distance);
        const left = cut(part.a, t);
        const right = cut(part.b, t);
        forward.push(cubic(left));
        backward.push(cubic(right, true));
        a = left[3];
        b = right[3];
        break;
      }
    }

    const middle = lerpPoint(a, b, .5);
    const front = [
      middle[0] - (b[1] - a[1]) * .075,
      middle[1] + (b[0] - a[0]) * .075
    ];
    const cap = `Q ${fmt(front)} ${fmt(b)}`;

    ribbon.shape.setAttribute("d", [
      `M ${fmt(ribbon.origin)}`,
      ...forward, cap, ...backward.reverse(), "Z"
    ].join(" "));

    ribbon.edge.setAttribute("d", `M ${fmt(a)} ${cap}`);
    ribbon.edge.setAttribute("opacity", String(
      .76 * smooth(progress / .12) *
      (1 - smooth((progress - .8) / .2))
    ));

    ribbon.tip = lerpPoint(middle, front, .5);
  }

  // 固定种子让重播、变速和拖动进度时的轨迹完全一致。
  let seed = 97381;
  function random() {
    seed = (Math.imul(1664525, seed) + 1013904223) >>> 0;
    return seed / 4294967296;
  }

  const particles = [];
  const count = Math.max(0, Math.floor(CONFIG.particlesPerRibbon));

  ribbons.forEach((ribbon, lane) => {
    for (let i = 0; i < count; i++) {
      const depth = random();
      particles.push({
        lane,
        life: 460 + random() * 450,
        arrival: mix(ribbon.start + 65, ribbon.end - 30,
          count > 1 ? i / (count - 1) : .5),
        spread: (random() - .5) * (.52 + .26 * depth),
        reach: .58 + random() * .48,
        bend: .2 + random() * .26,
        phase: random() * TAU,
        size: (.55 + depth * .85) * CONFIG.particleSize,
        brightness: .32 + depth * .46,
        tail: .015 + random() * .035,
        depth
      });
    }
  });

  let dark = true;
  let view;
  let currentTime = 0;
  let running = false;
  let frame = 0;
  let lastTick = 0;

  function measure() {
    const box = stage.getBoundingClientRect();
    const icon = symbol.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.max(1, Math.round(box.width * dpr));
    canvas.height = Math.max(1, Math.round(box.height * dpr));
    if (ctx) ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const scale = icon.width / 249;
    view = {
      w: box.width,
      h: box.height,
      scale,
      left: icon.left - box.left + 5 * scale,
      top: icon.top - box.top + 5 * scale,
      size: icon.width,
      reach: Math.min(box.width * .47, icon.width * 3),
      unit: Math.max(.75, icon.width / 140)
    };
  }

  function screenPoint(p, angle) {
    const x = p[0] - 119.5;
    const y = p[1] - 128;
    const cos = Math.cos(angle);
    const sin = Math.sin(angle);
    return {
      x: view.left + (119.5 + x * cos - y * sin) * view.scale,
      y: view.top + (128 + x * sin + y * cos) * view.scale
    };
  }

  function glow(x, y, radius, rgb, strength) {
    if (strength <= .001) return;
    const gradient = ctx.createRadialGradient(x, y, 0, x, y, radius);
    gradient.addColorStop(0, `rgba(${rgb},${strength})`);
    gradient.addColorStop(.34, `rgba(${rgb},${strength * .48})`);
    gradient.addColorStop(1, `rgba(${rgb},0)`);
    ctx.fillStyle = gradient;
    ctx.fillRect(x - radius, y - radius, radius * 2, radius * 2);
  }

  function particlePoint(p, u, target) {
    const remaining = 1 - u;
    const side = p.lane === 0 ? -1 : 1;
    const radius = view.reach * p.reach * remaining ** 1.22;
    const bend = Math.sin(Math.PI * u);
    const drift = Math.sin(p.phase + u * 4) * remaining;

    return {
      x: target.x + side * radius,
      y: target.y + radius * (
        p.spread + side * p.bend * bend + drift * .11
      )
    };
  }

  function drawEffects(time, angle) {
    if (!ctx) return;
    ctx.clearRect(0, 0, view.w, view.h);
    ctx.save();
    ctx.globalCompositeOperation = dark ? "lighter" : "source-over";
    ctx.lineCap = "round";

    const center = screenPoint([119.5, 128], 0);
    const illumination = smooth(range(time, 120, 970));
    const settle = smooth(range(time, 1720, 2590));

    glow(center.x, center.y, view.size * 1.48,
      dark ? "91,81,210" : "135,125,211",
      illumination * (dark ? .18 : .085) * (1 - settle * .77));

    const targets = ribbons.map(ribbon => screenPoint(ribbon.tip, angle));
    ribbons.forEach((ribbon, i) => {
      const strength =
        smooth(range(time, ribbon.start - 120, ribbon.start + 220)) *
        (1 - smooth(range(time, ribbon.end - 300, ribbon.end + 90)));
      glow(targets[i].x, targets[i].y, view.size * .35,
        i === 0 ? "147,114,255" : "99,159,255",
        strength * (dark ? .34 : .14));
    });

    const colors = dark
      ? ["#a18aff", "#83b5ff"]
      : ["#7555c5", "#4378c5"];

    for (const p of particles) {
      const u = (time - p.arrival + p.life) / p.life;
      if (u <= 0 || u >= 1) continue;

      const alpha = p.brightness * smooth(u / .19) *
        (1 - smooth((u - .80) / .20)) * smooth(range(time, 0, 190));
      if (alpha < .012) continue;

      const target = targets[p.lane];
      const head = particlePoint(p, u, target);
      const tail = particlePoint(p, Math.max(0, u - p.tail), target);

      // 远处细、近处饱满；接近笔锋时降低透明度，保留折带轮廓。
      const size = p.size * view.unit * mix(.72, 1.16, smooth(u));
      ctx.globalAlpha = alpha * (dark ? .50 : .36);
      ctx.strokeStyle = colors[p.lane];
      ctx.lineWidth = size * .78;
      ctx.beginPath();
      ctx.moveTo(tail.x, tail.y);
      ctx.lineTo(head.x, head.y);
      ctx.stroke();

      ctx.globalAlpha = alpha * (dark ? .92 : .79);
      ctx.fillStyle = colors[p.lane];
      ctx.beginPath();
      ctx.arc(head.x, head.y, size * .73, 0, TAU);
      ctx.fill();

      // 只给少数前景粒子加亮芯，避免高密度区域泛白。
      if (p.depth > .78 && u > .48) {
        ctx.globalAlpha = alpha * .65 * smooth((u - .48) / .2);
        ctx.fillStyle = dark ? "#f1edff" : "#dad8ff";
        ctx.beginPath();
        ctx.arc(head.x, head.y, size * .29, 0, TAU);
        ctx.fill();
      }
    }

    ctx.restore();
  }

  function render(time) {
    currentTime = Math.max(0, Math.min(SCORE_END, time));
    for (const ribbon of ribbons) grow(ribbon, currentTime);

    const angle = -6 * (1 - smooth(range(currentTime, 160, 2180)));
    motion.setAttribute("transform", `rotate(${angle} 119.5 128)`);
    drawEffects(currentTime, angle * Math.PI / 180);

    const lettering = smooth(range(currentTime, 1570, 2330));
    title.style.opacity = lettering.toFixed(3);
    title.style.transform = `translateY(${(1 - lettering) * 6}px)`;
  }


  let animationDone = false;
  let appReady = false;
  let dismissed = false;
  const speed = readSpeed();

  function dismiss() {
    if (dismissed) return;
    dismissed = true;
    stop();
    root.classList.add("splash-leaving");
    window.setTimeout(() => root.remove(), FADE_MS + 60);
  }

  // 动画跑完并且应用就绪才离开：既保证动画至少播放 BASE_DURATION_MS / speed（≥1.5 秒），
  // 又不会在应用还没加载完时把一片空白的界面露出来。
  function tryDismiss() {
    if (animationDone && appReady) dismiss();
  }

  function finish() {
    stop();
    render(SCORE_END);
    animationDone = true;
    tryDismiss();
  }

  // 时钟按实际经过的时间推进，与屏幕刷新率无关。
  function advance(now) {
    const delta = Math.max(0, now - lastTick);
    lastTick = Math.max(lastTick, now);
    const next = currentTime + delta * speed * SCORE_END / BASE_DURATION_MS;
    if (next >= SCORE_END) finish();
    else render(next);
  }

  function tick(now) {
    if (!running) return;
    advance(now);
    if (running) frame = requestAnimationFrame(tick);
  }

  function stop() {
    cancelAnimationFrame(frame);
    frame = 0;
    running = false;
  }

  function play() {
    stop();
    if (reducedMotion.matches) {
      finish();
      return;
    }
    render(0);
    lastTick = performance.now();
    running = true;
    frame = requestAnimationFrame(tick);
  }

  function applyAppearance() {
    dark = systemDark.matches;
    root.dataset.appearance = dark ? "dark" : "light";
    if (view) render(currentTime);
  }

  window.addEventListener("poemai:app-ready", () => { appReady = true; tryDismiss(); });
  window.addEventListener("resize", () => {
    if (dismissed) return;
    measure();
    render(currentTime);
  }, { passive: true });
  systemDark.addEventListener("change", applyAppearance);
  window.setTimeout(() => { appReady = true; animationDone = true; dismiss(); }, FAILSAFE_MS);

  measure();
  applyAppearance();
  play();
})();
