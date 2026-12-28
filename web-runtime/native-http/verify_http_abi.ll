target triple = "x86_64-unknown-linux-gnu"

%span = type { ptr, i64 }
%bytes = type { ptr, i64, ptr }
%header = type { %span, %span }
%request_view = type { %span, %span, %span, i64 }
%event = type { i64, i32, i32 }
%response_head = type { ptr, i64, i16 }
%frame_state = type { i64, i32, i32 }
%host_v1 = type { i32, i32, ptr, ptr, ptr, ptr, ptr, ptr, ptr }
%app_v1 = type { i32, i32, ptr, ptr, ptr, ptr }

@pyr_http_llvm_layout = constant [12 x i64] [
    i64 ptrtoint (ptr getelementptr (%span, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%bytes, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%header, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%request_view, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%event, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%response_head, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%frame_state, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%host_v1, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%app_v1, ptr null, i64 1) to i64),
    i64 ptrtoint (ptr getelementptr (%response_head, ptr null, i32 0, i32 2) to i64),
    i64 ptrtoint (ptr getelementptr (%frame_state, ptr null, i32 0, i32 1) to i64),
    i64 ptrtoint (ptr getelementptr (%frame_state, ptr null, i32 0, i32 2) to i64)
]

declare i32 @pyr_http_frame_init(ptr, i64)

define i32 @pyr_http_llvm_init(ptr %frame, i64 %generation) {
entry:
    %status = call i32 @pyr_http_frame_init(ptr %frame, i64 %generation)
    ret i32 %status
}
