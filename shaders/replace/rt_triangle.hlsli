// Byte addresses of the three float3 positions used by a committed hit.
// The build and clone passes store offsets relative to the copy so that a
// relocated copy needs no fixups. A nonzero first word is the original ABI.
uint3 rt_triangle(uint copy, uint geometry, uint primitive)
{
    if (copy == RT_NONE)
        return RT_NONE;
    uint geometries = rt_pool.Load(copy);
    if (geometries != 0u)
    {
        if (geometry >= geometries)
            return RT_NONE;
        uint2 first = rt_pool.Load2(copy + 4u + 4u * geometry);
        if (primitive >= first.y - first.x)
            return RT_NONE;
        uint base = copy + 4u * (geometries + 2u) + 36u * (first.x + primitive);
        return base + uint3(0, 12, 24);
    }

    // Indexed ABI. A zero vertex offset denotes an expanded geometry
    // inside a mixed copy. Only nonempty BLAS copies have a pool address.
    if (geometry >= rt_pool.Load(copy + 4u))
        return RT_NONE;
    uint3 entry = rt_pool.Load3(copy + 8u + 12u * geometry);
    if (primitive >= entry.x)
        return RT_NONE;
    uint data = copy + entry.y;
    if (entry.z == 0u)
        return data + 36u * primitive + uint3(0, 12, 24);
    uint2 packed = rt_pool.Load2(data + 8u * primitive);
    uint3 indices = uint3(packed.x & 65535u, packed.x >> 16u, packed.y);
    return copy + entry.z + 12u * indices;
}
