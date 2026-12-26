#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct order {
    char name[16];
    int count;
};

static int copy_name(struct order *order, const char *from, size_t size) {
    char *room = malloc(8);
    memcpy(room, from, size);
    memcpy(order->name, room, 8);
    free(room);
    return (int)size;
}

static int divide(int total, int count) {
    return total / count;
}

int parse(const uint8_t *data, size_t size) {
    struct order order = {{0}, 1};
    char *text = calloc(size + 1, 1);
    memcpy(text, data, size);
    const char *name = strstr(text, "name=");
    const char *count = strstr(text, "count=");
    int result = 0;
    if (name != NULL) {
        result = copy_name(&order, name + 5, strcspn(name + 5, "&\n"));
    }
    if (count != NULL) {
        result += divide(1000, atoi(count + 6));
    }
    if (strstr(text, "coupon=VIP") != NULL) {
        volatile int *nowhere = NULL;
        *nowhere = result;
    }
    free(text);
    return result;
}

#ifdef FUZZER
int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size) {
    parse(data, size);
    return 0;
}
#else
int main(int argc, char **argv) {
    static uint8_t data[1 << 20];
    FILE *file = argc > 1 ? fopen(argv[1], "rb") : stdin;
    size_t size = fread(data, 1, sizeof data, file);
    printf("%d\n", parse(data, size));
    return 0;
}
#endif
