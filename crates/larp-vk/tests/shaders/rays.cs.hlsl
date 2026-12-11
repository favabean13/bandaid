// Rays along +z from the user data's origins through the structure at view heap slot 0 (or,
// with ROOT, the root SRV of parameter 0); each thread stores what it hit (instance ID,
// distance, front face, primitive) at slot 1, or all ones for a miss.
[[vk::binding(0, 0)]] cbuffer User : register(b0) {
    float4 origins[4];
};
#ifdef ROOT
[[vk::binding(256, 1)]] RaytracingAccelerationStructure scene;
#define SCENE scene
#else
[[vk::binding(0, 2)]] RaytracingAccelerationStructure scenes[];
#define SCENE scenes[0]
#endif
[[vk::binding(0, 2)]] RWByteAddressBuffer hits[];

[numthreads(4, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    RayQuery<RAY_FLAG_NONE> q;
    RayDesc ray;
    ray.Origin = origins[id.x].xyz;
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0;
    ray.TMax = 100;
    q.TraceRayInline(SCENE, RAY_FLAG_NONE, 0xFF, ray);
    while (q.Proceed()) {
    }
    uint4 hit = uint4(0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF);
    if (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
        hit = uint4(q.CommittedInstanceID(), asuint(q.CommittedRayT()),
                    q.CommittedTriangleFrontFace() ? 1 : 0, q.CommittedPrimitiveIndex());
    }
    hits[1].Store4(id.x * 16, hit);
}
