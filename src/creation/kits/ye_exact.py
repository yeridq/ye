import json
import traceback
from fractions import Fraction
from pathlib import Path
from tempfile import NamedTemporaryFile


def _square(matrix):
    rows = [list(row) for row in matrix]
    if any(len(row) != len(rows) for row in rows):
        raise ValueError("Expected a square matrix")
    if any(not isinstance(x, (int, Fraction)) for row in rows for x in row):
        raise TypeError("Use integers or fractions for exact arithmetic")
    return rows


def det(matrix):
    a = _square(matrix)
    if not a:
        return 1
    sign = prev = 1
    integral = all(isinstance(x, int) for row in a for x in row)
    for k in range(len(a) - 1):
        pivot = next((i for i in range(k, len(a)) if a[i][k]), None)
        if pivot is None:
            return 0
        if pivot != k:
            a[pivot], a[k] = a[k], a[pivot]
            sign = -sign
        row = a[k]
        for other in a[k + 1:]:
            for j in range(k + 1, len(a)):
                val = row[k] * other[j] - other[k] * row[j]
                other[j] = val // prev if integral else Fraction(val, prev)
        prev = row[k]
    return sign * a[-1][-1]


def solve(matrix, rhs):
    a, b = _square(matrix), list(rhs)
    if len(a) != len(b) or any(not isinstance(v, (int, Fraction)) for v in b):
        raise ValueError("Expected one integer or fraction per row")
    for row, v in zip(a, b):
        row.append(v)
    for k in range(len(a)):
        pivot = next((i for i in range(k, len(a)) if a[i][k]), None)
        if pivot is None:
            raise ValueError("Singular matrix")
        a[pivot], a[k] = a[k], a[pivot]
        a[k] = [Fraction(v, a[k][k]) for v in a[k]]
        for i, row in enumerate(a):
            if i != k and row[k]:
                a[i] = [v - row[k] * u for v, u in zip(row, a[k])]
    return [row[-1] for row in a]


def _packed_product(left, right, mod):
    size = len(left)
    width = max(1, ((size * (mod - 1)**2).bit_length() + 7) // 8)
    packed = [int.from_bytes(b"".join(x.to_bytes(width, "little") for x in row), "little")
              for row in right]
    product = []
    for row in left:
        digits = sum(x * y for x, y in zip(row, packed) if x).to_bytes(size * width, "little")
        product.append([int.from_bytes(digits[j:j + width], "little") % mod
                        for j in range(0, len(digits), width)])
    return product


def matpow(matrix, n, mod=None):
    a = _square(matrix)
    if not isinstance(n, int) or n < 0:
        raise ValueError("Expected a nonnegative integer exponent")
    if mod is not None and (not isinstance(mod, int) or mod < 1 or
                            any(not isinstance(v, int) for r in a for v in r)):
        raise ValueError("Modular powers need an integer matrix and a positive integer modulus")
    size = len(a)
    pack = mod is not None and size >= 12 and mod.bit_length() <= 512
    if pack:
        a = [[x % mod for x in row] for row in a]

    def mul(left, right):
        if pack:
            return _packed_product(left, right, mod)
        product = [[0] * size for _ in left]
        for row, out in zip(left, product):
            for k, x in enumerate(row):
                if x:
                    for j, y in enumerate(right[k]):
                        out[j] += x * y
            if mod:
                for j, v in enumerate(out):
                    out[j] = v % mod
        return product

    result = [[int(i == j and mod != 1) for j in range(size)] for i in range(size)]
    while n:
        if n & 1:
            result = mul(result, a)
        n >>= 1
        if n:
            a = mul(a, a)
    return result


def batch(cases, output=None):
    values, errors = [], []
    for index, case in enumerate(cases, 1):
        try:
            answer = case()
            if isinstance(answer, bool) or not isinstance(answer, (str, int, Fraction)):
                raise TypeError("Return an exact integer, fraction or string")
            values.append(str(answer))
        except Exception as exc:
            frame = traceback.extract_tb(exc.__traceback__)[-1]
            reason = str(exc) or frame.line or type(exc).__name__
            errors.append(f"error: case {index} {getattr(case, '__name__', '')} at "
                          f"{frame.filename}:{frame.lineno} {type(exc).__name__}: {reason}")
    if errors:
        raise ValueError("\n".join(errors))
    if not values:
        raise ValueError("Expected at least one case")
    data = json.dumps(values)
    if output is not None:
        path = Path(output)
        stream = NamedTemporaryFile("w", encoding="utf-8", delete=False, dir=path.parent)
        temp = Path(stream.name)
        try:
            with stream:
                stream.write(data + "\n")
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)
    print(data)
    return values
