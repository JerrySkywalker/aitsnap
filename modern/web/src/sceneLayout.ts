// SPDX-License-Identifier: Apache-2.0
import type { CaptureRect as Rect } from './LiveCapturePreview';

export type MissingSource = 'fail' | 'skip' | 'placeholder';
export type LayerOptions = {
  crop: Rect | null;
  rotateDegrees: number;
  preserveAspect: boolean;
  visible: boolean;
  locked: boolean;
  missingSource: MissingSource;
  groupId?: number;
};
export type Layer = Rect & {assetId: string; options?: LayerOptions};
export type Background = [number, number, number, number];
export type Scene = {width: number; height: number; layers: Layer[]; background?: Background};
export const defaultLayerOptions: LayerOptions = {
  crop: null, rotateDegrees: 0, preserveAspect: false, visible: true, locked: false, missingSource: 'fail',
};
const maxLayers = 16;
const historyLimit = 32;

export type History = {current: Scene; past: Scene[]; future: Scene[]};

export function record(history: History, next: Scene): History {
  if (next === history.current) return history;
  return {current: next, past: [...history.past, history.current].slice(-historyLimit), future: []};
}

export function undo(history: History): History {
  const previous = history.past.at(-1);
  if (!previous) return history;
  return {current: previous, past: history.past.slice(0, -1), future: [history.current, ...history.future]};
}

export function redo(history: History): History {
  const [next, ...future] = history.future;
  if (!next) return history;
  return {current: next, past: [...history.past, history.current], future};
}

type Unit = {members: number[]; locked: boolean; left: number; right: number; top: number; bottom: number};

export function units(layers: Layer[], selected: number[]): Unit[] {
  const picked = new Set(selected);
  const groups = new Set(selected.map(index => layers[index]?.options?.groupId).filter(id => id !== undefined));
  const buckets = new Map<number, number[]>();
  layers.forEach((layer, index) => {
    const group = layer.options?.groupId;
    if (!picked.has(index) && (group === undefined || !groups.has(group))) return;
    const key = group === undefined ? index : -group;
    const bucket = buckets.get(key);
    if (bucket) bucket.push(index);
    else buckets.set(key, [index]);
  });
  return [...buckets.values()].map(members => {
    const items = members.map(index => layers[index]);
    return {
      members, locked: items.some(layer => layer.options?.locked),
      left: Math.min(...items.map(layer => layer.x)),
      right: Math.max(...items.map(layer => layer.x + layer.width)),
      top: Math.min(...items.map(layer => layer.y)),
      bottom: Math.max(...items.map(layer => layer.y + layer.height)),
    };
  });
}

export function isLayerLocked(layers: Layer[], index: number): boolean {
  return units(layers, [index])[0]?.locked ?? false;
}

export function toggleSelection(layers: Layer[], selected: number[], index: number): number[] {
  const unit = units(layers, [index])[0];
  if (!unit) return selected;
  if (unit.members.every(member => selected.includes(member))) {
    return selected.filter(member => !unit.members.includes(member));
  }
  return [...new Set([...selected, ...unit.members])];
}

function withGroup(layer: Layer, groupId: number | undefined): Layer {
  return {...layer, options: {...(layer.options ?? defaultLayerOptions), groupId}};
}

export function groupSelection(layers: Layer[], selected: number[], group: boolean): Layer[] {
  const selection = units(layers, selected);
  if (!selection.length || selection.some(unit => unit.locked)) return layers;
  if (group && selection.length < 2) return layers;
  const selectedIndices = new Set(selection.flatMap(unit => unit.members));
  const usedGroups = new Set(
    layers.filter((_, index) => !selectedIndices.has(index)).map(layer => layer.options?.groupId),
  );
  const available = Array.from({length: maxLayers}, (_, index) => index + 1)
    .find(id => !usedGroups.has(id));
  if (group && available === undefined) return layers;
  if (!group && ![...selectedIndices].some(index => layers[index].options?.groupId !== undefined)) return layers;
  return layers.map((layer, index) => selectedIndices.has(index) ? withGroup(layer, group ? available : undefined) : layer);
}

function positions(value: number): boolean {
  return Number.isInteger(value) && value >= -2147483648 && value <= 2147483647;
}

function offsets(layers: Layer[], axis: 'x' | 'y', shifts: Map<number, number>): Layer[] {
  if (![...shifts].every(([index, shift]) => positions(layers[index][axis] + shift))) return layers;
  if (![...shifts.values()].some(shift => shift !== 0)) return layers;
  return layers.map((layer, index) => {
    const shift = shifts.get(index);
    return shift ? {...layer, [axis]: layer[axis] + shift} : layer;
  });
}

export type Placement = 'left' | 'centerX' | 'right' | 'top' | 'centerY' | 'bottom' | 'spreadX' | 'spreadY';

export function placeSelection(layers: Layer[], selected: number[], placement: Placement): Layer[] {
  const selection = units(layers, selected);
  const distribute = placement === 'spreadX' || placement === 'spreadY';
  if (selection.length < (distribute ? 3 : 2) || selection.some(unit => unit.locked)) return layers;
  const horizontal = ['left','centerX','right','spreadX'].includes(placement);
  const axis = horizontal ? 'x' : 'y';
  const start = (unit: Unit) => horizontal ? unit.left : unit.top;
  const end = (unit: Unit) => horizontal ? unit.right : unit.bottom;
  const shifts = new Map<number, number>();
  const shift = (unit: Unit, by: number) => unit.members.forEach(index => shifts.set(index, by));
  const minimum = Math.min(...selection.map(start));
  const maximum = Math.max(...selection.map(end));

  if (distribute) {
    const ordered = selection.slice().sort((a, b) => start(a) - start(b));
    const last = ordered.at(-1)!;
    const span = end(last) - start(ordered[0]);
    const content = ordered.reduce((total, unit) => total + end(unit) - start(unit), 0);
    const gap = (span - content) / (ordered.length - 1);
    if (gap < 0) return layers;
    let cursor = start(ordered[0]);
    for (const unit of ordered) {
      shift(unit, Math.round(cursor) - start(unit));
      cursor += end(unit) - start(unit) + gap;
    }
  } else {
    for (const unit of selection) {
      if (placement === 'left' || placement === 'top') shift(unit, minimum - start(unit));
      else if (placement === 'right' || placement === 'bottom') shift(unit, maximum - end(unit));
      else shift(unit, Math.round((minimum + maximum - start(unit) - end(unit)) / 2));
    }
  }
  return offsets(layers, axis, shifts);
}

export function resizeLayer(layers: Layer[], index: number, rect: Rect): Layer[] {
  const unit = units(layers, [index])[0];
  if (!unit || unit.locked || !positions(rect.x) || !positions(rect.y)) return layers;
  const old = layers[index];
  const shiftX = rect.x - old.x;
  const shiftY = rect.y - old.y;
  if (!unit.members.every(member => positions(layers[member].x + shiftX) && positions(layers[member].y + shiftY))) return layers;
  if (shiftX === 0 && shiftY === 0 && rect.width === old.width && rect.height === old.height) return layers;
  return layers.map((layer, member) => {
    if (member === index) return {...layer, x: rect.x, y: rect.y, width: rect.width, height: rect.height};
    if (!unit.members.includes(member)) return layer;
    return {...layer, x: layer.x + shiftX, y: layer.y + shiftY};
  });
}

export function fitLayer(layers: Layer[], index: number, canvas: {width: number; height: number}): Layer[] {
  if (canvas.width < 1 || canvas.width > 4096 || canvas.height < 1 || canvas.height > 4096) return layers;
  const layer = layers[index];
  if (!layer || isLayerLocked(layers, index)) return layers;
  const fitted = resizeLayer(layers, index, {x: 0, y: 0, width: canvas.width, height: canvas.height});
  const target = fitted[index];
  if (target.x !== 0 || target.y !== 0 || target.width !== canvas.width || target.height !== canvas.height) return layers;
  if (target.options?.preserveAspect) return fitted;
  return fitted.map((entry, member) => member === index
    ? {...entry, options: {...(entry.options ?? defaultLayerOptions), preserveAspect: true}}
    : entry);
}
