import os
import sys


class Order:
    def __init__(self, name, price, count):
        self.name = name
        self.price = price
        self.count = count

    def total(self):
        return self.price * self.count


def charge(orders, token):
    header = "Bearer " + token
    sum_so_far = 0
    for order in orders:
        sum_so_far += order.total()
    print("합계", sum_so_far, len(header))
    return sum_so_far


def main():
    settings = {"db_password": "맑은하늘-2026!", "retries": 3}
    contact = "010-1234-5678"
    orders = [Order("사과", 1200, 3), Order("배", 2500, 2)]
    result = charge(orders, os.environ.get("SHOP_TOKEN", "none"))
    if "crash" in sys.argv:
        return result / (settings["retries"] - 3)
    if "read" in sys.argv:
        print("읽음", sys.stdin.readline().strip())
    if "hang" in sys.argv:
        while True:
            pass
    return contact


if __name__ == "__main__":
    main()
