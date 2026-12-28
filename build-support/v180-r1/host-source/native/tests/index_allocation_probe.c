/* Standalone comparison of identical indexed roots with two allocation layouts. */
#include "../src/backend/string_support.c"

static unsigned char prefix[4096];
static const unsigned char emoji[] = "\xf0\x9f\x99\x82";

static IndexedRoot *separate_root(uint64_t length, size_t bytes) {
    IndexedRoot *root = malloc(sizeof *root + bytes);
    if (!root) return NULL;
    void *index = malloc(((length + INDEX_STEP - 1) / INDEX_STEP) * sizeof(uint32_t));
    if (!index) { free(root); return NULL; }
    *root = (IndexedRoot){(unsigned char *)(root + 1), index, length, bytes, 4};
    return root;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    int split = strcmp(argv[1], "split") == 0;
    uint64_t iterations;
    if (scanf("%lu", &iterations) != 1) return 2;
    memset(prefix, 'x', sizeof prefix);
    uint64_t result = 0;
    for (uint64_t i = 0; i < iterations; ++i) {
        size_t size = sizeof prefix - i % 8;
        IndexedRoot *root = split ? separate_root(size + 1, size + 4) : allocate_indexed(size + 1, size + 4);
        if (!root) return 3;
        memcpy((unsigned char *)root->data, prefix, size);
        memcpy((unsigned char *)root->data + size, emoji, 4);
        build_offsets(root);
        result += indexed_position(root, i * 17 % root->length)[0];
        if (split) free((void *)root->offsets);
        free(root);
    }
    printf("%lu\n", result);
    return 0;
}
