#pragma once

#include <string>
#include <vector>

namespace protunel {

struct TunSnapshot
{
    std::vector<std::string> addresses;
    std::vector<std::string> routes;
    std::vector<std::string> excluded_routes;
    std::vector<std::string> dns_servers;
    std::vector<std::string> dns_domains;
    int mtu = 1500;
    bool redirect_gateway_v4 = false;
    bool redirect_gateway_v6 = false;
};

// Accumulates TunBuilderBase callbacks and normalizes them into a schema-valid TunSnapshot.
class TunBuilderState
{
  public:
    void reset();
    void add_address(const std::string &address, int prefix_length);
    void add_route(const std::string &address, int prefix_length);
    void add_route_cidr(const std::string &cidr);
    void exclude_route(const std::string &address, int prefix_length);
    void set_reroute_gw(bool ipv4, bool ipv6);
    void add_dns_server(const std::string &address);
    void add_dns_domain(const std::string &domain);
    void set_mtu(int mtu);

    // Finalize snapshot: merges extra_routes, adds default routes if redirect-gateway was set,
    // clamps MTU to [576, 9000] (>= 1280 if IPv6 present), deduplicates all lists.
    TunSnapshot finalize(const std::vector<std::string> &extra_routes) const;

    static std::string normalize_dns_domain(const std::string &raw);
    static bool is_valid_dns_domain(const std::string &domain);
    static bool is_ipv6_string(const std::string &s);

  private:
    TunSnapshot snap_;
    int raw_mtu_ = 0;
};

} // namespace protunel
