/* Included by the isolated order transport. The public host table is unchanged. */
#include "../../native/src/backend/list_support.h"
#include "../../native/src/backend/string_owner.h"

typedef struct {
    int64_t item_id, quantity;
    PyrHttpSpan name, price, note, query;
    const PyrHttpSpan *labels;
    uint64_t label_count;
} PyrOrderWire;

typedef struct { uint8_t present; PyrKeyView value; } OrderOptional;
typedef struct { PyrList *labels; OrderOptional note; } OrderDetails;
typedef struct { PyrKeyView name, price; int64_t quantity; OrderDetails *details; } OrderItem;
typedef struct { int64_t id; OrderItem *item; OrderOptional query; } OrderArgs;
typedef struct { uint64_t owners; PyrKeyView value; } OrderLabel;

_Static_assert(sizeof(PyrOrderWire) == 96, "typed wire layout");
_Static_assert(sizeof(OrderOptional) == 48 && offsetof(OrderOptional, value) == 8, "optional layout");
_Static_assert(sizeof(OrderLabel) == 48 && offsetof(OrderLabel, value) == 8, "label layout");
_Static_assert(sizeof(OrderDetails) == 56 && offsetof(OrderDetails, note) == 8, "details layout");
_Static_assert(sizeof(OrderItem) == 96 && offsetof(OrderItem, quantity) == 80 &&
               offsetof(OrderItem, details) == 88, "item layout");
_Static_assert(sizeof(OrderArgs) == 64 && offsetof(OrderArgs, query) == 16, "argument layout");

typedef int32_t (*OrderEval)(const PyrOrderWire *, PyrHttpBytes *);
extern int32_t pyr_http_a3_order_execute(const PyrHttpSpan *, const PyrHttpSpan *, const PyrHttpSpan *,
                                        OrderEval, PyrHttpBytes *);
static int32_t order_emit_projected(const OrderArgs *, PyrHttpBytes *);
extern void pyr_order_drop_bound_labels(PyrList *);

/* All spans borrow Rust str for this synchronous call. No native value is
 * returned across this boundary. The generated function returns owned bytes. */
static PyrKeyView order_view(PyrHttpSpan span) {
    uint64_t count = 0;
    for (uint64_t i = 0; i < span.length; ++i)
        count += (span.data[i] & 0xc0) != 0x80;
    return (PyrKeyView){span.data, count, span.length == count ? 9 : 16, span.length, NULL};
}

static OrderOptional order_optional(PyrHttpSpan span) {
    return span.data ? (OrderOptional){1, order_view(span)} : (OrderOptional){0};
}

static int32_t order_eval_validated(const PyrOrderWire *input, PyrHttpBytes *out) {
    PyrList *list = NULL;
    int status = pyr_native_list_new(&list, input->label_count, sizeof(PyrKeyView *), 1);
    if (status)
        return status;
    for (uint64_t index = 0; index < input->label_count; ++index) {
#ifdef PYR_S08_TYPED_FAULTS
        if (index == 1 && getenv("PYR_S08_FAIL_SECOND_LABEL")) {
            status = MEMORY_ERROR;
            goto done;
        }
#endif
        OrderLabel *label = malloc(sizeof(*label));
        if (!label) {
            status = MEMORY_ERROR;
            goto done;
        }
        *label = (OrderLabel){1, order_view(input->labels[index])};
        ((PyrKeyView **)list->data)[list->len++] = &label->value;
    }
    struct { uint64_t owners; OrderDetails value; } details = {1, {list, order_optional(input->note)}};
    struct { uint64_t owners; OrderItem value; } item = {
        1, {order_view(input->name), order_view(input->price), input->quantity, &details.value},
    };
    struct { uint64_t owners; OrderArgs value; } args = {1, {input->item_id, &item.value, order_optional(input->query)}};
    status = order_emit_projected(&args.value, out);
done:
    pyr_order_drop_bound_labels(list);
    return status;
}
