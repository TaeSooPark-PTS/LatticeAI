#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <pthread.h>
#include <unistd.h>

struct customer {
    int id;
    const char *greeting;
    char email[40];
    double balance;
    struct customer *next;
};

struct settings {
    char db_password[32];
    const char *api_key;
    int retries;
};

static int total(const struct customer *first, const struct settings *settings) {
    int sum = 0;
    const char *copy = settings->api_key;
    uint8_t raw[24];
    memcpy(raw, settings->db_password, sizeof raw);
    for (const struct customer *each = first; each; each = each->next) {
        sum += each->id * settings->retries;
    }
    printf("total %d %c%d\n", sum, copy[0], raw[0]);
    fflush(stdout);
    return sum;
}

static void *wait_here(void *unused) {
    for (;;) {
        sleep(1);
    }
    return unused;
}

int main(int count, char **words) {
    struct customer second = {7, "안녕하세요", "minji.kim@example.com", 12.5, NULL};
    struct customer first = {5, "hello", "jun@example.org", 0, &second};
    struct settings settings = {"correct-horse-battery", "key-51HxQ2eZvKYlo2C0", 3};
    char line[64] = "";
    if (count > 1 && !strcmp(words[1], "read")) {
        if (fgets(line, sizeof line, stdin)) {
            printf("read %s", line);
        }
    }
    int sum = total(&first, &settings);
    if (count > 1 && !strcmp(words[1], "crash")) {
        struct customer *missing = NULL;
        sum += missing->id;
    }
    if (count > 1 && !strcmp(words[1], "wait")) {
        pthread_t helper;
        pthread_create(&helper, NULL, wait_here, NULL);
        printf("ready\n");
        fflush(stdout);
        volatile int go = 0;
        while (!go) {
            usleep(20000);
        }
        printf("released %d\n", go);
    }
    if (count > 1 && !strcmp(words[1], "hang")) {
        for (volatile int turns = 0;; turns++) {
        }
    }
    return sum == 0;
}
