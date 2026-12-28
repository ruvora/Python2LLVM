/* Independent list[str] lifetime model. This file is not linked into the compiler. */
#include <assert.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

typedef struct { unsigned references; char text[12]; } Buffer;
typedef struct { const char *view; Buffer *owner; } Element;
static unsigned created, destroyed, retained;

static Element owned(const char *text) {
    Buffer *root = malloc(sizeof(*root));
    assert(root);
    root->references = 1;
    strcpy(root->text, text);
    ++created;
    return (Element){root->text, root};
}

static Element move(Element *from) {
    Element to = *from;
    *from = (Element){0};
    return to;
}

static Element retain(Element value) {
    if (value.owner) {
        ++value.owner->references;
        ++retained;
    }
    return value;
}

static void drop(Element *value) {
    Buffer *root = value->owner;
    *value = (Element){0};
    if (root && --root->references == 0) {
        free(root);
        ++destroyed;
    }
}

int main(void) {
    Element *list = calloc(3, sizeof(*list));
    assert(list);
    list[0] = (Element){"static", NULL};
    Element temp = owned("owned");
    list[1] = move(&temp);
    list[2] = owned("deleted");
    Element outside = retain(list[2]);

    /* Failure discards a prepared array before any ownership transfer. */
    Element *prepared = malloc(6 * sizeof(*prepared));
    assert(prepared);
    memcpy(prepared, list, 3 * sizeof(*prepared));
    free(prepared);
    assert(!strcmp(list[1].view, "owned") && destroyed == 0);

    /* Publication moves the existing ownership from the old slots. */
    Element *grown = calloc(6, sizeof(*grown));
    assert(grown);
    for (size_t i = 0; i < 3; ++i) grown[i] = move(&list[i]);
    free(list);
    Element result = move(&grown[1]);
    grown[1] = owned("replacement");
    drop(&grown[2]);
    assert(!strcmp(outside.view, "deleted"));
    assert(!strcmp(result.view, "owned"));

    /* Recoverable partial clone: clean only the newly initialized prefix. */
    Element slice[2] = {0};
    slice[0] = retain(grown[1]);
    drop(&slice[0]);
    assert(!strcmp(grown[1].view, "replacement"));

    for (size_t i = 0; i < 3; ++i) drop(&grown[i]);
    free(grown);
    drop(&result);
    drop(&outside);
    assert(created == 3 && destroyed == 3 && retained == 2 && !temp.owner);
}
