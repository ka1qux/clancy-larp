// Raw lamp shadows (half rate: 1 tile per workgroup, work list at T1 + 448) for Ray Reconstruction.
#define LAMP_TILES 1u
#define LAMP_WORK_OFF 448u
#include "lamp_trace.hlsli"
