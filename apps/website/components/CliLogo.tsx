"use client";

import { useEffect, useState } from "react";
import { CLI_FRAMES } from "../lib/cli-frames";

/** Time each frame is shown, the pace the CLI plays the same frames at. */
const FRAME_MS = 45;

/**
 * A character cell, in the proportion a terminal draws one.
 *
 * JetBrains Mono advances 0.6em against a line box of 1em, so the cell is 12 by 20 rather than
 * square. Getting this wrong does not corrupt the wordmark, it squashes it.
 */
const CELL_WIDTH = 12;
const CELL_HEIGHT = 20;

/** Stroke thickness, and where the two strokes of a double line sit inside the cell. */
const STROKE = 2;
const COLUMN_X = [3, 7];
const ROW_Y = [7, 11];

/** Left, top, width and height. */
type Rect = [number, number, number, number];

/** A full cell. */
const SOLID = "█";

/** A cell of dark shade. The mark beside the wordmark is drawn in these, and only it is. */
const SHADE = "▓";

/**
 * The double box-drawing glyphs, as the strokes they are made of.
 *
 * A corner is two nested right angles: the outer stroke turns at the outer corner and the inner
 * stroke at the inner one, which is what gives the wordmark its outline.
 */
const BOX: Record<string, Rect[]> = {
  "═": [
    [0, ROW_Y[0], CELL_WIDTH, STROKE],
    [0, ROW_Y[1], CELL_WIDTH, STROKE],
  ],
  "║": [
    [COLUMN_X[0], 0, STROKE, CELL_HEIGHT],
    [COLUMN_X[1], 0, STROKE, CELL_HEIGHT],
  ],
  "╔": [
    [COLUMN_X[0], ROW_Y[0], CELL_WIDTH - COLUMN_X[0], STROKE],
    [COLUMN_X[0], ROW_Y[0], STROKE, CELL_HEIGHT - ROW_Y[0]],
    [COLUMN_X[1], ROW_Y[1], CELL_WIDTH - COLUMN_X[1], STROKE],
    [COLUMN_X[1], ROW_Y[1], STROKE, CELL_HEIGHT - ROW_Y[1]],
  ],
  "╗": [
    [0, ROW_Y[0], COLUMN_X[1] + STROKE, STROKE],
    [COLUMN_X[1], ROW_Y[0], STROKE, CELL_HEIGHT - ROW_Y[0]],
    [0, ROW_Y[1], COLUMN_X[0] + STROKE, STROKE],
    [COLUMN_X[0], ROW_Y[1], STROKE, CELL_HEIGHT - ROW_Y[1]],
  ],
  "╚": [
    [COLUMN_X[0], ROW_Y[1], CELL_WIDTH - COLUMN_X[0], STROKE],
    [COLUMN_X[0], 0, STROKE, ROW_Y[1] + STROKE],
    [COLUMN_X[1], ROW_Y[0], CELL_WIDTH - COLUMN_X[1], STROKE],
    [COLUMN_X[1], 0, STROKE, ROW_Y[0] + STROKE],
  ],
  "╝": [
    [0, ROW_Y[1], COLUMN_X[1] + STROKE, STROKE],
    [COLUMN_X[1], 0, STROKE, ROW_Y[1] + STROKE],
    [0, ROW_Y[0], COLUMN_X[0] + STROKE, STROKE],
    [COLUMN_X[0], 0, STROKE, ROW_Y[0] + STROKE],
  ],
};

/** Every frame as rows of glyphs, without the mark. */
const UNTRIMMED = CLI_FRAMES.map((frame) =>
  frame.split("\n").map((row) => [...row.replaceAll(SHADE, " ")]),
);

/**
 * The rows and columns any frame draws in.
 *
 * All frames are cut by the same amount, so the logo stands still while it plays.
 */
function drawnArea(grids: string[][][]) {
  let top = Infinity;
  let bottom = -1;
  let left = Infinity;
  for (const grid of grids) {
    grid.forEach((row, y) => {
      const x = row.findIndex((glyph) => glyph !== " ");
      if (x === -1) return;
      top = Math.min(top, y);
      bottom = Math.max(bottom, y);
      left = Math.min(left, x);
    });
  }
  return { top, bottom, left };
}

const AREA = drawnArea(UNTRIMMED);

/** Every frame cut to that area. */
const GRIDS = UNTRIMMED.map((grid) =>
  Array.from({ length: AREA.bottom - AREA.top + 1 }, (_, y) =>
    (grid[AREA.top + y] ?? []).slice(AREA.left),
  ),
);

const ROWS = GRIDS[0]?.length ?? 0;

const COLUMNS = Math.max(...GRIDS.flat().map((row) => row.length));

/** The rectangles one frame draws. */
function toRectangles(grid: string[][]) {
  return grid.flatMap((row, y) => rowRectangles(row, y));
}

function rowRectangles(row: string[], y: number) {
  const rectangles: Rect[] = [];
  let x = 0;
  while (x < row.length) {
    if (row[x] === SOLID) {
      // One rectangle per unbroken run, rather than one per cell.
      const start = x;
      while (row[x] === SOLID) x += 1;
      rectangles.push([
        start * CELL_WIDTH,
        y * CELL_HEIGHT,
        (x - start) * CELL_WIDTH,
        CELL_HEIGHT,
      ]);
      continue;
    }
    for (const [left, top, width, height] of BOX[row[x]] ?? []) {
      rectangles.push([
        x * CELL_WIDTH + left,
        y * CELL_HEIGHT + top,
        width,
        height,
      ]);
    }
    x += 1;
  }
  return rectangles;
}

const FRAMES = GRIDS.map(toRectangles);

function draw(rectangles: Rect[]) {
  return rectangles.map(([x, y, width, height]) => (
    <rect
      key={`${x}-${y}-${width}`}
      x={x}
      y={y}
      width={width}
      height={height}
    />
  ));
}

/**
 * The CLI wordmark animation, played once at the CLI's pace and held on its last frame.
 *
 * The CLI has one font and a fixed cell, so blocks, box-drawing glyphs and spaces line up there.
 * A browser has neither: the blocks and the box come from one font and the spaces from another,
 * and the moment their advances disagree, or one of them arrives late, every row shifts by a
 * different amount and the letters come apart. Drawing each frame as rectangles removes the
 * question, and an SVG with a viewBox takes whatever size the stylesheet gives it.
 */
export function CliLogo() {
  const [index, setIndex] = useState(0);
  const last = FRAMES.length - 1;

  useEffect(() => {
    if (index >= last) {
      return;
    }
    // some people get dizzy from animations and turn them off in their system. for them we jump
    // right to the last picture.
    const reduce = window.matchMedia(
      "(prefers-reduced-motion: reduce)",
    ).matches;
    const timer = window.setTimeout(
      () => setIndex((at) => (reduce ? last : at + 1)),
      reduce ? 0 : FRAME_MS,
    );
    // if you leave the page in the middle, the timer has to go too.
    return () => window.clearTimeout(timer);
  }, [index, last]);

  const frame = FRAMES[Math.min(index, last)];

  return (
    <svg
      className="cli-logo"
      viewBox={`0 0 ${COLUMNS * CELL_WIDTH} ${ROWS * CELL_HEIGHT}`}
      role="img"
      aria-label="Piramid"
      shapeRendering="crispEdges"
    >
      <g className="cli-logo-lit">{draw(frame)}</g>
    </svg>
  );
}
