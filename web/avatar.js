"use strict";

// Procedural pixel-art pig avatars.
//
// pigAvatar(seed) returns an SVG pixel-art pig on an 18×18 canvas. The seed (an agent's identity) is
// hashed, and the hash picks one option for each part below, so the same
// agent always gets the same pig and different agents almost never match.
//
// A pig is drawn into a 16×16 grid of one-letter codes, layer by layer:
// background, head, ears, snout, eyes, markings, accessory. Codes map to
// colors at the end: K outline, P pig, D pig shade, W white, B blush,
// S spot, M mud, A accessory, a accessory shade, 1 and 2 background.
(() => {
  const SIZE = 16;
  // The pig's 16×16 grid sits inside an 18×18 canvas.
  const CANVAS = SIZE + 2;
  const INK = "#1c1b19";

  // [base, shade]
  const PIGS = [
    ["#ffb4c4", "#f27a98"], // pink
    ["#ffd0a8", "#f29b6b"], // peach
    ["#f9a0b4", "#d8587c"], // rose
    ["#c58f66", "#93603c"], // cocoa
    ["#cdc8d4", "#9d96aa"], // grey
    ["#fff1d6", "#f0c394"], // cream
    ["#ffd65a", "#e6a11f"], // gold
    ["#cdbfff", "#9f8be0"], // lilac
    ["#b9ecc6", "#74c690"], // mint
    ["#f4b08a", "#cf7447"], // ginger
  ];
  const SPOTS = ["#7a4a2b", "#3a343f", "#ffffff", "#b06a3a"];
  // [main, second]
  const BACKGROUNDS = [
    ["#ffe367", "#f5cf3a"],
    ["#cdbfff", "#b3a0f5"],
    ["#bfd8ff", "#9cc0f5"],
    ["#d6ed99", "#b9d86d"],
    ["#ffc1c6", "#f59aa2"],
    ["#eee9de", "#d9d0bd"],
    ["#a6e3dc", "#6fc7bd"],
    ["#ffc48a", "#f59e4c"],
    ["#4b4763", "#5f5a7a"], // dusk
  ];
  const ACCESSORY_COLORS = [
    ["#e5484d", "#b3262b"],
    ["#3b82f6", "#1d4ed8"],
    ["#f5b301", "#c58a00"],
    ["#2fa45a", "#1c7a3e"],
    ["#7c4ddb", "#5b2fb5"],
  ];

  const HEAD = [
    "................",
    "................",
    "................",
    "..KKKKKKKKKKKK..",
    ".KPPPPPPPPPPPPK.",
    ".KPPPPPPPPPPPPK.",
    "KPPPPPPPPPPPPPPK",
    "KPPPPPPPPPPPPPPK",
    "KPPPPPPPPPPPPPPK",
    "KPPPPPPPPPPPPPPK",
    "KPPPPPPPPPPPPPPK",
    "KPPPPPPPPPPPPPPK",
    ".KPPPPPPPPPPPPK.",
    ".KPPPPPPPPPPPPK.",
    "..KKKKKKKKKKKK..",
    "................",
  ];

  // Patches are [row, column, lines]; a space leaves the cell as it is.
  // Ear and eye patches describe the left side and are mirrored to the right.
  const EARS = {
    pointy: [1, 2, ["KK ", "KDK", "KDD"]],
    round: [1, 1, [" KK ", "KDDK", "KDDK"]],
    floppy: [2, 0, [" KKK", "KDDK", "KDK ", "KK  "]],
    small: [2, 2, ["KK ", "KDK"]],
  };
  const EYES = {
    big: [6, 3, ["KK", "KK"]],
    shine: [6, 3, ["WK", "KK"]],
    dot: [6, 3, ["  ", " K"]],
    sleepy: [6, 3, ["  ", "KK"]],
    happy: [6, 3, [" K", "K "]],
    wide: [6, 3, ["WW", "WK"]],
  };
  const SNOUTS = {
    wide: [8, 3, [" KKKKKKKK ", "KDDDDDDDDK", "KDKKDDKKDK", "KDDDDDDDDK", " KKKKKKKK "]],
    small: [9, 4, [" KKKKKK ", "KDDDDDDK", "KDKDDKDK", " KKKKKK "]],
    button: [9, 5, [" KKKK ", "KDDDDK", "KKDDKK", " KKKK "]],
  };
  const MARKINGS = {
    none: [],
    patch: [[4, 9, ["SSSS", " SSS", "  SS"]]],
    eyePatch: [[5, 2, ["SSSS", "S  S", "S  S", "SSSS"]]],
    freckles: [[9, 1, ["S", " ", "S"]], [9, 14, ["S", " ", "S"]], [10, 2, ["S"]], [10, 13, ["S"]]],
    stripe: [[4, 7, ["SS", "SS", "SS", "SS"]]],
  };
  const ACCESSORIES = {
    none: [],
    crown: [[1, 5, ["A AA A", "AAAAAA", "aaaaaa"]]],
    partyHat: [[0, 5, ["  WW  ", "  AA  ", " aAAa ", "AAaaAA"]]],
    bow: [[2, 9, ["AA AA", "AaWaA", "AA AA"]]],
    flower: [[2, 10, [" A ", "AWA", " A "]]],
    headband: [[4, 2, ["AAAAAAAAAAAA"]], [5, 2, ["a          a"]]],
    topHat: [[0, 5, ["KKKKKK", "KKKKKK", "AAAAAA", "KKKKKK"]], [3, 3, ["KK      KK"]]],
    shades: [[6, 1, ["KKKKKKKKKKKKKK", " KKKK KK KKKK "]]],
    tusks: [[11, 2, ["W"]], [12, 2, ["W"]], [11, 13, ["W"]], [12, 13, ["W"]]],
    leaf: [[1, 7, [" A", "Aa", "a "]]],
  };
  const PATTERNS = {
    plain: () => false,
    dots: (row, column) => row % 4 === 1 && column % 4 === 1,
    stripes: (row) => row % 4 < 2,
    diagonal: (row, column) => (row + column) % 6 < 2,
    ground: (row) => row >= 14,
    sun: (row, column) => row + column < 7,
    checks: (row, column) => (Math.floor(row / 4) + Math.floor(column / 4)) % 2 === 0,
  };

  // xmur3 string hash feeding a mulberry32 generator: small, fast, stable.
  function randomFrom(seed) {
    let hash = 1779033703 ^ seed.length;
    for (let index = 0; index < seed.length; index++) {
      hash = Math.imul(hash ^ seed.charCodeAt(index), 3432918353);
      hash = (hash << 13) | (hash >>> 19);
    }
    let state = hash;
    return () => {
      state = (state + 0x6d2b79f5) | 0;
      let value = Math.imul(state ^ (state >>> 15), 1 | state);
      value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
      return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
    };
  }

  function stamp(grid, [row, column, lines], mirror = false) {
    lines.forEach((line, lineIndex) => {
      Array.from(line).forEach((code, offset) => {
        if (code === " ") return;
        const targetRow = row + lineIndex;
        const targetColumn = mirror ? SIZE - 1 - (column + offset) : column + offset;
        if (targetRow >= 0 && targetRow < SIZE && targetColumn >= 0 && targetColumn < SIZE) {
          grid[targetRow][targetColumn] = code;
        }
      });
    });
  }

  // The choices for a seed, kept separate from drawing so they can be listed.
  function traits(seed) {
    const random = randomFrom(String(seed));
    const pick = (options) => options[Math.floor(random() * options.length)];
    const pig = Math.floor(random() * PIGS.length);
    const chosen = {
      pig,
      background: Math.floor(random() * BACKGROUNDS.length),
      pattern: pick(Object.keys(PATTERNS)),
      ears: pick(Object.keys(EARS)),
      eyes: pick(Object.keys(EYES)),
      wink: random() < 0.12,
      snout: pick(Object.keys(SNOUTS)),
      // Plain pigs stay the most common, so markings and accessories feel special.
      marking: random() < 0.45 ? pick(Object.keys(MARKINGS).slice(1)) : "none",
      spot: Math.floor(random() * SPOTS.length),
      accessory: random() < 0.6 ? pick(Object.keys(ACCESSORIES).slice(1)) : "none",
      accessoryColor: Math.floor(random() * ACCESSORY_COLORS.length),
      blush: random() < 0.5,
      mud: random() < 0.2 ? [random(), random(), random()] : null,
    };
    return chosen;
  }

  function draw(chosen) {
    const grid = HEAD.map((line) => Array.from(line));
    stamp(grid, EARS[chosen.ears]);
    stamp(grid, EARS[chosen.ears], true);
    for (const patch of MARKINGS[chosen.marking]) stamp(grid, patch);
    stamp(grid, SNOUTS[chosen.snout]);
    if (chosen.blush) {
      stamp(grid, [8, 1, ["BB"]]);
      stamp(grid, [8, 1, ["BB"]], true);
    }
    if (chosen.accessory !== "shades") {
      stamp(grid, EYES[chosen.eyes]);
      stamp(grid, EYES[chosen.wink ? "sleepy" : chosen.eyes], true);
    }
    if (chosen.mud) {
      // A few mud flecks on the chin and cheeks, clear of the eyes and snout.
      const places = [[13, 3], [13, 6], [13, 9], [13, 12], [12, 2], [12, 13], [5, 2], [5, 13]];
      for (const value of chosen.mud) {
        const [row, column] = places[Math.floor(value * places.length)];
        if (grid[row][column] === "P") grid[row][column] = "M";
      }
    }
    for (const patch of ACCESSORIES[chosen.accessory]) stamp(grid, patch);

    // Frame the pig with one cell of background on every side, so the head
    // never touches the avatar's border.
    const pattern = PATTERNS[chosen.pattern];
    const framed = [];
    for (let row = 0; row < CANVAS; row++) {
      const line = [];
      for (let column = 0; column < CANVAS; column++) {
        const code = grid[row - 1]?.[column - 1] ?? ".";
        line.push(code !== "." ? code : pattern(row, column) ? "2" : "1");
      }
      framed.push(line);
    }
    return framed;
  }

  function colors(chosen) {
    const [base, shade] = PIGS[chosen.pig];
    const [backgroundMain, backgroundSecond] = BACKGROUNDS[chosen.background];
    const [accessory, accessoryShade] = ACCESSORY_COLORS[chosen.accessoryColor];
    return {
      K: INK,
      P: base,
      D: shade,
      W: "#ffffff",
      B: shade,
      S: SPOTS[chosen.spot],
      M: "#6b4a2e",
      A: accessory,
      a: accessoryShade,
      1: backgroundMain,
      2: backgroundSecond,
    };
  }

  const SVG = "http://www.w3.org/2000/svg";

  function pigAvatar(seed, label) {
    const chosen = traits(seed);
    const grid = draw(chosen);
    const palette = colors(chosen);
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "0 0 " + CANVAS + " " + CANVAS);
    svg.setAttribute("shape-rendering", "crispEdges");
    svg.setAttribute("class", "pig-avatar");
    if (label) {
      svg.setAttribute("role", "img");
      svg.setAttribute("aria-label", label);
    } else {
      svg.setAttribute("aria-hidden", "true");
    }
    // One rectangle per run of equal cells keeps the SVG small.
    grid.forEach((line, row) => {
      let start = 0;
      for (let column = 1; column <= CANVAS; column++) {
        if (column < CANVAS && line[column] === line[start]) continue;
        const rect = document.createElementNS(SVG, "rect");
        rect.setAttribute("x", start);
        rect.setAttribute("y", row);
        rect.setAttribute("width", column - start);
        rect.setAttribute("height", 1);
        rect.setAttribute("fill", palette[line[start]]);
        svg.append(rect);
        start = column;
      }
    });
    return svg;
  }

  // Replaces the contents of `holder` with the avatar for `seed`, unless it
  // already shows that one.
  function setPigAvatar(holder, seed) {
    if (holder.dataset.avatarSeed === seed) return;
    holder.dataset.avatarSeed = seed;
    holder.replaceChildren(pigAvatar(seed));
  }

  window.pigAvatar = pigAvatar;
  window.setPigAvatar = setPigAvatar;
  window.pigAvatarTraits = traits;
})();
