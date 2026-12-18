namespace Shop.Core;

/// <summary>An order and the address its receipt goes to.</summary>
public sealed record Order(string Id, string Email, decimal Total);
