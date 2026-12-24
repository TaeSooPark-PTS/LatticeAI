import json
import sys

import tax


def total(order):
    return sum(row["price"] * row["count"] for row in order["rows"])


def report(text):
    order = json.loads(text)
    average = total(order) / len(order["rows"])
    return tax.add(average)


if __name__ == "__main__":
    print(report(sys.stdin.read()))
