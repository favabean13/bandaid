// Indirect dispatches with a count (`ExecuteIndirect` of a dispatch signature with a count
// buffer), which Vulkan has no command for: copies the first `max` argument records into
// `to`, tightly packed, with the group counts of those at or past the count made zero, so that
// `max` plain indirect dispatches of `to` run what D3D12's would. Buffers by address.
struct Push {
    uint64_t from;
    uint64_t count;
    uint64_t to;
    uint stride;
    uint max;
};
[[vk::push_constant]] Push p;

[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    if (i >= p.max) {
        return;
    }
    uint3 groups = uint3(0, 0, 0);
    if (i < vk::RawBufferLoad<uint>(p.count, 4)) {
        groups = vk::RawBufferLoad<uint3>(p.from + uint64_t(i) * p.stride, 4);
    }
    vk::RawBufferStore<uint3>(p.to + uint64_t(i) * 12, groups, 4);
}
