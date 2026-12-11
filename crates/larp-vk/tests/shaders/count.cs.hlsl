// Counts the groups run into the raw buffer at the view heap slot the user data names.
[[vk::binding(0, 0)]] cbuffer User : register(b0) {
    uint slot;
};
[[vk::binding(0, 2)]] RWByteAddressBuffer counters[];

[numthreads(1, 1, 1)]
void main() {
    uint was;
    counters[slot].InterlockedAdd(0, 1, was);
}
