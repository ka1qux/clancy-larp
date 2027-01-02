// Raw lamp shadows (full adaptive rate: 1 tile per workgroup, work list at T1 + 416) for Ray Reconstruction.
#define LAMP_TILES 1u
#define LAMP_WORK_OFF 416u
#include "lamp_trace.hlsli"
