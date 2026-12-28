#include "io_receive_program.h"
#include <stdlib.h>

typedef struct { PyrReceiveStep input; PyrBytes result; } ChildSlot;

struct PyrReceiveProgram {
    PyrExternalReceive *active;
    PyrReactor *reactor;
    size_t cursor, count, left, right;
    PyrReceiveConcat concat;
    PyrBytes result;
    enum PyrReadTaskState state;
    int failure;
    ChildSlot children[];
};

static int drop_active(PyrReceiveProgram *frame) {
    if (frame->active == NULL) {
        return 0;
    }
    int status = pyr_external_receive_drop(frame->active);
    frame->active = NULL;
    return status;
}

static void release_children(PyrReceiveProgram *frame) {
    for (size_t i = 0; i < frame->cursor; ++i) {
        free(frame->children[i].result.allocation);
        frame->children[i].result = (PyrBytes){0};
    }
}

static int fail(PyrReceiveProgram *frame, int status) {
    drop_active(frame);
    release_children(frame);
    frame->failure = status;
    frame->state = PYR_TASK_FAILED;
    return status;
}

static int launch(PyrReceiveProgram *frame) {
    PyrReceiveStep input = frame->children[frame->cursor].input;
    return pyr_external_receive_start(&frame->active, frame->reactor,
                                      input.port, input.limit, input.timeout);
}

static int advance(PyrReceiveProgram *frame, int status) {
    while (status == 0) {
        uint64_t generation;
        int64_t deadline;
        if (pyr_external_receive_info(frame->active, &generation, &deadline) == PYR_TASK_WAITING) {
            return 0;
        }
        status = pyr_external_receive_take(frame->active, &frame->children[frame->cursor].result);
        if (status != 0) {
            break;
        }
        ++frame->cursor;
        status = drop_active(frame);
        if (status != 0) {
            break;
        }
        if (frame->cursor == frame->count) {
            PyrBytes left = frame->children[frame->left].result;
            PyrBytes right = frame->children[frame->right].result;
            status = frame->concat(&frame->result, left.data, left.length, right.data, right.length);
            if (status == 0) {
                release_children(frame);
                frame->state = PYR_TASK_COMPLETE;
                return 0;
            }
            break;
        }
        status = launch(frame);
    }
    return fail(frame, status);
}

int pyr_receive_program_start(PyrReceiveProgram **out, PyrReactor *reactor,
    const PyrReceiveStep *steps, size_t count, size_t left, size_t right, PyrReceiveConcat concat) {
    if (*out != NULL || count < 2 || count > PYR_RECEIVE_MAX_STEPS || left >= count || right >= count
        || reactor->fd < 0 || steps[0].port <= 0 || steps[0].port > UINT16_MAX
        || steps[0].limit < 0 || steps[0].limit > 64 * 1024 * 1024
        || steps[0].timeout < 0 || steps[0].timeout > 60000) {
        return VALUE_ERROR;
    }
    PyrReceiveProgram *frame = malloc(sizeof(*frame) + count * sizeof(frame->children[0]));
    if (frame == NULL) {
        return MEMORY_ERROR;
    }
    *frame = (PyrReceiveProgram){.reactor = reactor, .count = count, .left = left, .right = right,
        .concat = concat, .state = PYR_TASK_WAITING};
    for (size_t i = 0; i < count; ++i) {
        frame->children[i] = (ChildSlot){.input = steps[i]};
    }
    int status = advance(frame, launch(frame));
    if (status != 0) {
        free(frame);
        return status;
    }
    *out = frame;
    return 0;
}

int pyr_receive_program_event(PyrReceiveProgram *frame, uint64_t generation) {
    uint64_t current;
    int64_t deadline;
    if (pyr_receive_program_info(frame, &current, &deadline) != PYR_TASK_WAITING
        || generation != current) {
        return VALUE_ERROR;
    }
    return advance(frame, pyr_external_receive_event(frame->active, generation));
}

int pyr_receive_program_expire(PyrReceiveProgram *frame) {
    if (frame->state != PYR_TASK_WAITING) {
        return frame->failure;
    }
    return advance(frame, pyr_external_receive_expire(frame->active));
}

int pyr_receive_program_info(PyrReceiveProgram *frame, uint64_t *generation, int64_t *deadline) {
    if (frame->state == PYR_TASK_WAITING) {
        return pyr_external_receive_info(frame->active, generation, deadline);
    }
    *generation = 0;
    *deadline = -1;
    return frame->state;
}

int pyr_receive_program_cancel(PyrReceiveProgram *frame) {
    if (frame->state == PYR_TASK_WAITING || frame->state == PYR_TASK_COMPLETE) {
        int status = drop_active(frame);
        release_children(frame);
        free(frame->result.allocation);
        frame->result = (PyrBytes){0};
        frame->state = PYR_TASK_CANCELLED;
        return status;
    }
    return 0;
}

int pyr_receive_program_take(PyrReceiveProgram *frame, PyrBytes *out) {
    if (out->allocation != NULL || frame->state != PYR_TASK_COMPLETE) {
        return VALUE_ERROR;
    }
    *out = frame->result;
    frame->result = (PyrBytes){0};
    frame->state = PYR_TASK_TAKEN;
    return 0;
}

int pyr_receive_program_drop(PyrReceiveProgram *frame) {
    int status = pyr_receive_program_cancel(frame);
    free(frame);
    return status;
}
