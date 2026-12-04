<html>
<?php
// Shapes and their areas.
namespace App\Shapes;

interface Shape
{
    public function area(): float;
}

class Point implements Shape
{
    const LIMIT = 10;
    private int $x = 0;

    public function __construct(int $x)
    {
        $this->x = $x;
    }

    public function area(): float
    {
        $f = fn($a) => $a * 2;
        return $f($this->x) + 1.5;
    }
}

function make(int $x): Point
{
    echo "made";
    return new Point($x);
}
