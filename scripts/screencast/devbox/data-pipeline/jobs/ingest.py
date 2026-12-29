"""Loads a day of orders into the warehouse."""

import csv
import sys
from pathlib import Path

LANDING = Path("/srv/landing/orders")
FIELDS = ("id", "placed", "total")


def rows(day):
    with open(LANDING / f"{day}.csv") as file:
        for row in csv.DictReader(file):
            yield tuple(row[name] for name in FIELDS)


def main(day):
    loaded = 0
    for row in rows(day):
        print(*row, sep="\t")
        loaded += 1
    print(f"{day}: {loaded} orders", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1])
