export type ToolLabel = {
  text?: string;
};

export function readCount(values: readonly number[], index: number): number {
  const value = values[index];
  if (value === undefined) {
    return 0;
  }
  return value;
}

export function labelOf(label: ToolLabel): string {
  if (label.text === undefined) {
    return "";
  }
  return label.text;
}

export function clamp(value: number, low: number, high: number): number {
  if (value < low) {
    return low;
  }
  if (value > high) {
    return high;
  }
  return value;
}

export function joinParts(parts: readonly string[]): string {
  let result = "";
  for (const part of parts) {
    if (part.length === 0) {
      continue;
    }
    if (result.length === 0) {
      result = part;
      continue;
    }
    result = `${result} ${part}`;
  }
  return result;
}

export function sumCounts(values: readonly number[]): number {
  let total = 0;
  for (const value of values) {
    total += value;
  }
  return total;
}
