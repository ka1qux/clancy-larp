// The title's own picture of light in the format of ours (src/render/pt.rs), where nothing was traced and the two formats differ.
//
//   dxc -T cs_6_0 -E main -Fo pt_stock.dxil pt_stock.hlsl

Texture2D<float4>   stock : register(t0);
RWTexture2D<float4> ours  : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    ours[id.xy] = stock.Load(int3(id.xy, 0));
}
