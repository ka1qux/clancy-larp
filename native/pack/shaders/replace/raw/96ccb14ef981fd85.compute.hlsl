// Raw lamp shadows (eighth rate: 4 tiles per workgroup, work list at T1 + 448) for Ray Reconstruction.
#define LAMP_TILES 4u
#define LAMP_WORK_OFF 448u
#include "lamp_trace.hlsli"
