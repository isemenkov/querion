// Shapes and their areas.
import { sqrt } from "./math";

const LIMIT: number = 10;

interface Shape {
  area(): number;
}

type Size = { width: number; height: number };

enum Color {
  Red,
  Green,
}

class Point implements Shape {
  private x: number;

  constructor(x: number) {
    this.x = x;
  }

  area(): number {
    return sqrt(this.x * 2.5);
  }
}

function make(x: number, size?: Size): Point {
  const double = (a: number): number => a * 2;
  return new Point(double(x));
}
