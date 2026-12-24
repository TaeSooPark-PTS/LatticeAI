#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

struct order {
    const char *name;
    int *price;
};

static char password[] = "db_password=Hunter2-Seoul-9981";
static char customer[] = "김민지 minji.kim@example.co.kr 010-2345-6789";

__attribute__((noinline)) static int price_of(struct order *order, int count) {
    char local[128];
    snprintf(local, sizeof local, "%s %s", password, customer);
    int total = 0;
    for (int i = 0; i < count; i++) total += order->price[i] + local[i % 8];
    return total;
}

static inline __attribute__((always_inline)) int with_tax(struct order *order) {
    return price_of(order, 3) * 11 / 10;
}

__attribute__((noinline)) int report(struct order *orders, int count) {
    int sum = 0;
    for (int i = 0; i < count; i++) sum += with_tax(&orders[i]);
    return sum;
}

__attribute__((noinline)) int deeper(int depth) {
    volatile char room[512];
    room[depth % 512] = (char)depth;
    return deeper(depth + 1) + room[(depth + 3) % 512];
}

static void *wait_here(void *unused) {
    (void)unused;
    pause();
    return NULL;
}

static void tell(int number, siginfo_t *info, void *context) {
    printf("%d %p %p\n", number, (void *)info, context);
    fflush(stdout);
    pause();
}

int main(int argc, char **argv) {
    const char *way = argc > 1 ? argv[1] : "null";
    char *token = strdup("Authorization: Bearer abcDEF123456ghiJKL7890");
    pthread_t thread;
    pthread_create(&thread, NULL, wait_here, NULL);
    usleep(20000);
    int prices[3] = {1000, 2000, 3000};
    struct order orders[2] = {{"배", prices}, {"사과", NULL}};
    if (argc > 2) {
        struct sigaction action = {.sa_sigaction = tell, .sa_flags = SA_SIGINFO};
        sigaction(SIGSEGV, &action, NULL);
    }
    if (!strcmp(way, "abort")) abort();
    if (!strcmp(way, "deep")) return deeper(1);
    if (!strcmp(way, "wild")) orders[1].price = (int *)0x4141414141414141;
    if (!strcmp(way, "jump")) {
        void (*go)(void) = (void (*)(void))0x10;
        go();
    }
    int sum = report(orders, 2);
    printf("%d %s\n", sum, token);
    return 0;
}
