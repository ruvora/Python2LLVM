/* Called with the live result of the generated, checked A7-A endpoint. */
typedef struct {
    PyrKeyView name, price;
    int64_t quantity;
    const PyrList *labels;
} OrderPublicFields;

typedef struct {
    PyrHttpSpan name, price;
    int64_t quantity;
    const PyrHttpSpan *labels;
    uint64_t label_count;
} PublicOrderWire;

_Static_assert(offsetof(OrderPublicFields, labels) == 88, "compiler result prefix");
_Static_assert(sizeof(PublicOrderWire) == 56, "direct response ABI");

extern int32_t pyr_order_compute_bound(const OrderArgs *, void **);
extern int32_t pyr_order_render_bound(const void *, PyrHttpBytes *);
extern void pyr_order_drop_result(void *);
extern int32_t pyr_http_a3_project_order(const PublicOrderWire *, PyrHttpBytes *);

enum { ORDER_PROJECT_FALLBACK = 1, ORDER_WIRE_LIMIT = 1048576 };

static int direct_span(PyrHttpSpan *out, const PyrKeyView *field, uint64_t *budget) {
    PyrKeyView view;
    pyr_native_string_direct_view(&view, field->data, field->length, field->kind, field->auxiliary);
    if (view.kind != 9 && view.kind != 16)
        return 0;
    uint64_t bytes = view.kind == 9 ? view.length : view.auxiliary;
    /* Retain the old intermediate JSON size limit even on the direct path. */
    if (*budget < 16 || bytes > (*budget - 16) / 6)
        return 0;
    *budget -= 16 + bytes * 6;
    *out = (PyrHttpSpan){view.data, bytes};
    return 1;
}

static int32_t order_project_result(const OrderPublicFields *result, PyrHttpBytes *out) {
    uint64_t budget = ORDER_WIRE_LIMIT - 128;
    PublicOrderWire live = {0};
    if (!direct_span(&live.name, &result->name, &budget) || !direct_span(&live.price, &result->price, &budget))
        return ORDER_PROJECT_FALLBACK;
    const PyrList *list = result->labels;
    if (list->len > budget / 16)
        return ORDER_PROJECT_FALLBACK;
    PyrHttpSpan local[8];
    PyrHttpSpan *labels = local;
    if (list->len > sizeof(local) / sizeof(local[0])) {
        labels = malloc(list->len * sizeof(*labels));
        if (!labels)
            return MEMORY_ERROR;
    }
    int32_t status = ORDER_PROJECT_FALLBACK;
    PyrKeyView *const *values = list->data;
    for (uint64_t index = 0; index < list->len; ++index) {
        if (!direct_span(&labels[index], values[index], &budget))
            goto done;
    }
    live.quantity = result->quantity;
    live.labels = labels;
    live.label_count = list->len;
    status = pyr_http_a3_project_order(&live, out);
done:
    if (labels != local)
        free(labels);
    return status;
}

static void free_rendered_order(PyrHttpBytes *bytes) {
    free(bytes->allocation);
    *bytes = (PyrHttpBytes){0};
}

static int32_t order_emit_projected(const OrderArgs *args, PyrHttpBytes *out) {
    void *result = NULL;
    int32_t status = pyr_order_compute_bound(args, &result);
    if (status)
        return status;
    status = order_project_result(result, out);
    if (status == ORDER_PROJECT_FALLBACK) {
        /* Reuse the result. Never run the endpoint a second time. */
        PyrHttpBytes raw = {0};
        status = pyr_order_render_bound(result, &raw);
        if (!status) {
            PyrHttpSpan input = {raw.data, raw.length};
            status = pyr_http_project_json(&input, pyr_order_projection, pyr_order_projection_count, out);
        }
        free_rendered_order(&raw);
    }
    pyr_order_drop_result(result);
    return status;
}
