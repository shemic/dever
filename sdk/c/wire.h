#ifndef DEVER_WIRE_H
#define DEVER_WIRE_H
#include <yyjson.h>
#include "dever_ffi.h"
#define DEVER_MAX_BYTES (16U * 1024U * 1024U)
yyjson_doc *dever_parse(const char *data, size_t size, size_t extra_values, unsigned depth);
yyjson_doc *dever_receive(void);
int dever_send(yyjson_mut_doc *doc);
int dever_send_value(yyjson_val *value);
#endif
