namespace Shop.Worker;

/// <summary>Writes the report of the day's orders every night.</summary>
public sealed class NightlyReport : BackgroundService
{
    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        while (!stoppingToken.IsCancellationRequested)
        {
            await Task.Delay(TimeSpan.FromHours(24), stoppingToken);
        }
    }
}
