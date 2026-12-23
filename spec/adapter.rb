# frozen_string_literal: true

# Runs Shopify/liquid-spec against the engine:
#   cargo build --release --example spec
#   cd path/to/liquid-spec && bundle exec bin/liquid-spec run path/to/blazing-liquid/spec/adapter.rb
require "liquid/spec/cli/adapter_dsl"
require "liquid/spec/json_rpc/adapter"

LiquidSpec.setup do |ctx|
  require "liquid" # liquid-spec's own test drops subclass Liquid::Drop
  server = File.expand_path("../target/release/examples/spec", __dir__)
  ctx[:adapter] = Liquid::Spec::JsonRpc::Adapter.new(server, timeout: 10)
  ctx[:adapter].start
end

LiquidSpec.configure do |config|
  config.error_modes = [:strict2]
  config.render_error_modes = [:raise, :inline]
  config.missing_features = [
    :binary_data, # not representable in JSON, nor in this engine's UTF-8 strings
    :ruby_types, :ruby_drops, :template_factory, # need a Ruby runtime
    :strict2_blank_body_errors, # proposed behaviour; contradicts Shopify/liquid and other specs
    :shopify_tags, :shopify_objects, :shopify_filters, :shopify_includes, :shopify_blank,
    :shopify_error_handling, :shopify_error_format, :shopify_string_access,
  ]
end

LiquidSpec.compile do |ctx, source, parse_options|
  ctx[:template_id] = ctx[:adapter].compile(source, parse_options)
end

LiquidSpec.render do |ctx, assigns, render_options|
  ctx[:adapter].render(ctx[:template_id], assigns, render_options)
end
