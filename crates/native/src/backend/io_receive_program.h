#ifndef PYR_NATIVE_IO_RECEIVE_PROGRAM_H
#define PYR_NATIVE_IO_RECEIVE_PROGRAM_H

#include "io_external_receive.h"

enum { PYR_RECEIVE_MAX_STEPS = 32 };
typedef struct PyrReceiveProgram PyrReceiveProgram;
typedef struct { int64_t port, limit, timeout; } PyrReceiveStep;

/* The generated descriptor is copied before start returns. Until termination
 * exactly one child owns a registration. Completed child results are owned
 * by typed slots in the parent frame and cannot be taken separately. */
int pyr_receive_program_start(PyrReceiveProgram **out, PyrReactor *reactor,
    const PyrReceiveStep *steps, size_t count, size_t left, size_t right, PyrReceiveConcat concat);
int pyr_receive_program_event(PyrReceiveProgram *frame, uint64_t generation);
int pyr_receive_program_expire(PyrReceiveProgram *frame);
int pyr_receive_program_info(PyrReceiveProgram *frame, uint64_t *generation, int64_t *deadline);
int pyr_receive_program_cancel(PyrReceiveProgram *frame);
int pyr_receive_program_take(PyrReceiveProgram *frame, PyrBytes *out);
int pyr_receive_program_drop(PyrReceiveProgram *frame);

int pyr_generated_program_start(PyrReceiveProgram **out, PyrReactor *reactor,
    int64_t first_port, int64_t second_port, int64_t limit, int64_t timeout);
int pyr_generated_program_event(PyrReceiveProgram *frame, uint64_t generation);
int pyr_generated_program_expire(PyrReceiveProgram *frame);
int pyr_generated_program_info(PyrReceiveProgram *frame, uint64_t *generation, int64_t *deadline);
int pyr_generated_program_cancel(PyrReceiveProgram *frame);
int pyr_generated_program_take(PyrReceiveProgram *frame, PyrBytes *out);
int pyr_generated_program_drop(PyrReceiveProgram *frame);

#endif
