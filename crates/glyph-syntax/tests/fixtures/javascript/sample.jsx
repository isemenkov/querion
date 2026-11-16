// Shapes and their areas.
import { sqrt } from "./math";

const LIMIT = 10;

class Point {
  constructor(x, y) {
    this.x = x;
    this.y = y;
  }

  move(dx) {
    this.x += dx;
    return sqrt(dx * 2.5);
  }
}

function area(shape) {
  const double = (a) => a * 2;
  return double(shape.size);
}

const point = { x: 1, y: 2 };

export const View = () => <div className="view">{point.x}</div>;
