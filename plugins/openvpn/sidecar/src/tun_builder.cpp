#include "tun_builder.hpp"

#include <algorithm>
#include <cctype>

namespace protunel {

namespace {

void push_unique(std::vector<std::string> &vec, const std::string &val)
{
    if (val.empty())
        return;
    if (std::find(vec.begin(), vec.end(), val) == vec.end())
        vec.push_back(val);
}

std::string strip_ip_brackets_and_port(const std::string &raw)
{
    if (raw.empty())
        return {};
    if (raw.front() == '[')
    {
        auto close = raw.find(']');
        if (close != std::string::npos)
            return raw.substr(1, close - 1);
    }
    // IPv4 with optional :port (single colon).
    auto first_colon = raw.find(':');
    auto last_colon = raw.rfind(':');
    if (first_colon != std::string::npos && first_colon == last_colon)
        return raw.substr(0, first_colon);
    return raw;
}

} // namespace

void TunBuilderState::reset()
{
    snap_ = TunSnapshot{};
    snap_.mtu = 0;
    raw_mtu_ = 0;
}

bool TunBuilderState::is_ipv6_string(const std::string &s)
{
    return s.find(':') != std::string::npos;
}

void TunBuilderState::add_address(const std::string &address, int prefix_length)
{
    if (address.empty() || prefix_length < 0)
        return;
    const int max_prefix = is_ipv6_string(address) ? 128 : 32;
    if (prefix_length > max_prefix)
        return;
    push_unique(snap_.addresses, address + "/" + std::to_string(prefix_length));
}

void TunBuilderState::add_route(const std::string &address, int prefix_length)
{
    if (address.empty() || prefix_length < 0)
        return;
    const int max_prefix = is_ipv6_string(address) ? 128 : 32;
    if (prefix_length > max_prefix)
        return;
    push_unique(snap_.routes, address + "/" + std::to_string(prefix_length));
}

void TunBuilderState::add_route_cidr(const std::string &cidr)
{
    if (cidr.find('/') == std::string::npos)
        return;
    push_unique(snap_.routes, cidr);
}

void TunBuilderState::exclude_route(const std::string &address, int prefix_length)
{
    if (address.empty() || prefix_length < 0)
        return;
    const int max_prefix = is_ipv6_string(address) ? 128 : 32;
    if (prefix_length > max_prefix)
        return;
    push_unique(snap_.excluded_routes, address + "/" + std::to_string(prefix_length));
}

void TunBuilderState::set_reroute_gw(bool ipv4, bool ipv6)
{
    if (ipv4)
        snap_.redirect_gateway_v4 = true;
    if (ipv6)
        snap_.redirect_gateway_v6 = true;
}

void TunBuilderState::add_dns_server(const std::string &address)
{
    std::string clean = strip_ip_brackets_and_port(address);
    push_unique(snap_.dns_servers, clean);
}

std::string TunBuilderState::normalize_dns_domain(const std::string &raw)
{
    size_t b = 0;
    size_t e = raw.size();
    while (b < e && std::isspace(static_cast<unsigned char>(raw[b])))
        ++b;
    while (e > b && std::isspace(static_cast<unsigned char>(raw[e - 1])))
        --e;

    std::string d = raw.substr(b, e - b);
    while (d.rfind("*.", 0) == 0)
        d.erase(0, 2);
    while (!d.empty() && d.front() == '.')
        d.erase(0, 1);
    while (!d.empty() && d.back() == '.')
        d.pop_back();
    return d;
}

bool TunBuilderState::is_valid_dns_domain(const std::string &domain)
{
    if (domain.empty() || domain.size() > 253)
        return false;
    size_t pos = 0;
    while (pos < domain.size())
    {
        size_t dot = domain.find('.', pos);
        if (dot == std::string::npos)
            dot = domain.size();
        size_t len = dot - pos;
        if (len == 0 || len > 63)
            return false;
        unsigned char first = static_cast<unsigned char>(domain[pos]);
        unsigned char last = static_cast<unsigned char>(domain[dot - 1]);
        if (!std::isalnum(first) || !std::isalnum(last))
            return false;
        for (size_t i = pos; i < dot; ++i)
        {
            unsigned char c = static_cast<unsigned char>(domain[i]);
            if (!std::isalnum(c) && c != '-')
                return false;
        }
        if (dot == domain.size())
            break;
        pos = dot + 1;
    }
    return true;
}

void TunBuilderState::add_dns_domain(const std::string &domain)
{
    std::string norm = normalize_dns_domain(domain);
    if (is_valid_dns_domain(norm))
        push_unique(snap_.dns_domains, norm);
}

void TunBuilderState::set_mtu(int mtu)
{
    raw_mtu_ = mtu;
}

TunSnapshot TunBuilderState::finalize(const std::vector<std::string> &extra_routes) const
{
    TunSnapshot out = snap_;

    for (const auto &r : extra_routes)
    {
        if (r.find('/') != std::string::npos)
            push_unique(out.routes, r);
    }

    if (out.redirect_gateway_v4)
        push_unique(out.routes, "0.0.0.0/0");
    if (out.redirect_gateway_v6)
        push_unique(out.routes, "::/0");

    bool has_ipv6 = false;
    for (const auto &a : out.addresses)
    {
        if (is_ipv6_string(a))
        {
            has_ipv6 = true;
            break;
        }
    }

    int mtu = raw_mtu_ > 0 ? raw_mtu_ : 1500;
    const int min_mtu = has_ipv6 ? 1280 : 576;
    if (mtu < min_mtu)
        mtu = min_mtu;
    if (mtu > 9000)
        mtu = 9000;
    out.mtu = mtu;

    return out;
}

} // namespace protunel
