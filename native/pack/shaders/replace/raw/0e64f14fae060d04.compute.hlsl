// Raw lamp shadows (quarter rate: 2 tiles per workgroup, work list at T1 + 416) for Ray Reconstruction.
#define LAMP_TILES 2u
#define LAMP_WORK_OFF 416u
#include "lamp_trace.hlsli"
