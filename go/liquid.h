// C ABI of the engine; see src/ffi.rs. Text is UTF-8 with an explicit length.
#include <stddef.h>
#include <stdint.h>

// Starts with: const char *ptr; size_t len; (last output or error), char *cur, *end; (free memory)
typedef struct bl_ctx bl_ctx;
typedef struct bl_template bl_template;
typedef struct bl_partials bl_partials;

typedef struct {
  uint64_t render_length, render_score, assign_score, cumulative_render_score, cumulative_assign_score,
    filter_score;
} bl_limits;

// Asks for the property key[..len] of container id, or for the whole container if key is null.
// Returns 0 with the property in *out; 1 with the whole container; 2 if that is an object whose
// keys are not in order.
typedef int32_t (*bl_ask)(uintptr_t user, uint32_t id, const char *key, size_t len, void *out);

bl_ctx *bl_new(bl_ask ask, uintptr_t user);
void *bl_reserve(bl_ctx *, size_t size);
// Releases what a large render left behind, including its output.
void bl_reset(bl_ctx *);
bl_partials *bl_partials_new(void);
void bl_partials_drop(bl_partials *);
int32_t bl_partials_add(bl_ctx *, bl_partials *, const char *name, size_t name_len, const char *source, size_t len);
bl_template *bl_parse(bl_ctx *, const char *source, size_t len);
void bl_template_drop(bl_template *);
// Puts the names of the variables into the buffer, each after its length as 4 bytes, little-endian.
void bl_variables(bl_ctx *, const bl_template *);
int32_t bl_render(bl_ctx *, const bl_template *, const bl_partials *, int32_t strict, double now, int32_t utc_offset,
                  const bl_limits *);
