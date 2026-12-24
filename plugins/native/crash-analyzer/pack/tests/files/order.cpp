#if defined(_WIN32)
#define SHOWN __declspec(dllexport)
#else
#define SHOWN __attribute__((visibility("default")))
#endif

namespace shop {

struct Order {
    const char *name;
    int *price;
    __attribute__((noinline)) int total(int count) const;
};

int Order::total(int count) const {
    volatile char local[64] = "db_password=Hunter2-Seoul-9981";
    int sum = 0;
    for (int i = 0; i < count; i++) sum += price[i] + local[i % 8];
    return sum;
}

static inline __attribute__((always_inline)) int with_tax(const Order &order) {
    return order.total(3) * 11 / 10;
}

__attribute__((noinline)) int report(const Order *orders, int count) {
    int sum = 0;
    for (int i = 0; i < count; i++) sum += with_tax(orders[i]);
    return sum;
}

}

extern "C" SHOWN int start() {
    int prices[3] = {1000, 2000, 3000};
    shop::Order orders[2] = {{"pear", prices}, {"apple", nullptr}};
    return shop::report(orders, 2) + 1;
}
